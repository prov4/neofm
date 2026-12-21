//! Embed an interactive terminal application inside neofm.
//!
//! A child process (lazygit, fzf, ...) is spawned on a pseudo terminal. Its
//! output is fed through a small VT parser into an in-memory character grid,
//! which ratatui draws into a centered rectangle covering roughly 80% of the
//! screen. Keyboard events are encoded back into the PTY, so the application
//! behaves exactly as it does normally — it just lives inside neofm instead of
//! taking over the real terminal.

use anyhow::{anyhow, Context, Result};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::Frame;
use std::ffi::CString;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::io::{AsRawFd, FromRawFd, RawFd};
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use vte::{Params, Parser, Perform};

/// Rectangle used for embedded terminal views.
pub fn embedded_area(width: u16, height: u16) -> Rect {
    let w = if width <= 24 {
        width
    } else {
        ((width as u32 * 80) / 100).max(24).min(width as u32) as u16
    };
    let h = if height <= 6 {
        height
    } else {
        ((height as u32 * 80) / 100).max(6).min(height as u32) as u16
    };
    Rect {
        x: (width - w) / 2,
        y: (height - h) / 2,
        width: w,
        height: h,
    }
}

#[derive(Clone, Copy)]
struct Cell {
    ch: char,
    style: Style,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            style: Style::default(),
        }
    }
}

/// A minimal VT100-style screen: enough of the protocol for gocui/lazygit.
struct Screen {
    cols: usize,
    rows: usize,
    cells: Vec<Cell>,
    cx: usize,
    cy: usize,
    saved: (usize, usize),
    top: usize,
    bottom: usize, // exclusive
    fg: Option<Color>,
    bg: Option<Color>,
    mods: Modifier,
    writer: Arc<Mutex<File>>,
}

impl Screen {
    fn new(cols: usize, rows: usize, writer: Arc<Mutex<File>>) -> Self {
        Self {
            cols,
            rows,
            cells: vec![Cell::default(); cols * rows],
            cx: 0,
            cy: 0,
            saved: (0, 0),
            top: 0,
            bottom: rows,
            fg: None,
            bg: None,
            mods: Modifier::empty(),
            writer,
        }
    }

    fn style(&self) -> Style {
        Style {
            fg: self.fg,
            bg: self.bg,
            add_modifier: self.mods,
            ..Style::default()
        }
    }

    fn blank(&self) -> Cell {
        Cell {
            ch: ' ',
            style: Style {
                bg: self.bg,
                ..Style::default()
            },
        }
    }

    fn set(&mut self, x: usize, y: usize, cell: Cell) {
        if x < self.cols && y < self.rows {
            self.cells[y * self.cols + x] = cell;
        }
    }

    fn erase(&mut self, y: usize, from: usize, to: usize) {
        if y >= self.rows {
            return;
        }
        let blank = self.blank();
        for x in from.min(self.cols)..to.min(self.cols) {
            self.cells[y * self.cols + x] = blank;
        }
    }

    fn clear(&mut self) {
        let blank = self.blank();
        self.cells.fill(blank);
    }

    fn reset_style(&mut self) {
        self.fg = None;
        self.bg = None;
        self.mods = Modifier::empty();
    }

    fn scroll_up(&mut self, n: usize) {
        for _ in 0..n.min(self.bottom.saturating_sub(self.top)) {
            for y in self.top..self.bottom.saturating_sub(1) {
                for x in 0..self.cols {
                    self.cells[y * self.cols + x] = self.cells[(y + 1) * self.cols + x];
                }
            }
            let blank = self.blank();
            let last = self.bottom.saturating_sub(1);
            for x in 0..self.cols {
                self.cells[last * self.cols + x] = blank;
            }
        }
    }

    fn scroll_down(&mut self, n: usize) {
        for _ in 0..n.min(self.bottom.saturating_sub(self.top)) {
            for y in (self.top + 1..self.bottom).rev() {
                for x in 0..self.cols {
                    self.cells[y * self.cols + x] = self.cells[(y - 1) * self.cols + x];
                }
            }
            let blank = self.blank();
            for x in 0..self.cols {
                self.cells[self.top * self.cols + x] = blank;
            }
        }
    }

    fn line_feed(&mut self) {
        if self.cy + 1 >= self.bottom {
            self.scroll_up(1);
        } else {
            self.cy += 1;
        }
    }

    fn reverse_index(&mut self) {
        if self.cy <= self.top {
            self.scroll_down(1);
        } else {
            self.cy -= 1;
        }
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        if cols == self.cols && rows == self.rows {
            return;
        }
        let mut cells = vec![Cell::default(); cols * rows];
        for y in 0..rows.min(self.rows) {
            for x in 0..cols.min(self.cols) {
                cells[y * cols + x] = self.cells[y * self.cols + x];
            }
        }
        self.cells = cells;
        self.cols = cols;
        self.rows = rows;
        self.cx = self.cx.min(cols.saturating_sub(1));
        self.cy = self.cy.min(rows.saturating_sub(1));
        self.top = self.top.min(rows.saturating_sub(1));
        self.bottom = self.bottom.min(rows);
        if self.bottom <= self.top {
            self.top = 0;
            self.bottom = rows;
        }
    }

    fn reply(&self, text: &str) {
        if let Ok(mut writer) = self.writer.lock() {
            let _ = writer.write_all(text.as_bytes());
            let _ = writer.flush();
        }
    }

    fn sgr(&mut self, params: &Params) {
        let codes: Vec<u16> = params
            .iter()
            .map(|p| p.first().copied().unwrap_or(0))
            .collect();
        if codes.is_empty() {
            self.reset_style();
            return;
        }
        let mut i = 0;
        while i < codes.len() {
            match codes[i] {
                0 => self.reset_style(),
                1 => self.mods.insert(Modifier::BOLD),
                2 => self.mods.insert(Modifier::DIM),
                3 => self.mods.insert(Modifier::ITALIC),
                4 => self.mods.insert(Modifier::UNDERLINED),
                7 => self.mods.insert(Modifier::REVERSED),
                21 | 22 => {
                    self.mods.remove(Modifier::BOLD);
                    self.mods.remove(Modifier::DIM);
                }
                23 => self.mods.remove(Modifier::ITALIC),
                24 => self.mods.remove(Modifier::UNDERLINED),
                27 => self.mods.remove(Modifier::REVERSED),
                30..=37 => self.fg = Some(ansi_color(codes[i] - 30, false)),
                40..=47 => self.bg = Some(ansi_color(codes[i] - 40, false)),
                90..=97 => self.fg = Some(ansi_color(codes[i] - 90, true)),
                100..=107 => self.bg = Some(ansi_color(codes[i] - 100, true)),
                38 | 48 => {
                    let is_fg = codes[i] == 38;
                    if i + 1 < codes.len() && codes[i + 1] == 5 && i + 2 < codes.len() {
                        let color = Color::Indexed((codes[i + 2] & 0xff) as u8);
                        if is_fg {
                            self.fg = Some(color);
                        } else {
                            self.bg = Some(color);
                        }
                        i += 2;
                    } else if i + 4 < codes.len() && codes[i + 1] == 2 {
                        let color = Color::Rgb(
                            (codes[i + 2] & 0xff) as u8,
                            (codes[i + 3] & 0xff) as u8,
                            (codes[i + 4] & 0xff) as u8,
                        );
                        if is_fg {
                            self.fg = Some(color);
                        } else {
                            self.bg = Some(color);
                        }
                        i += 4;
                    }
                }
                39 => self.fg = None,
                49 => self.bg = None,
                _ => {}
            }
            i += 1;
        }
    }
}

fn ansi_color(n: u16, bright: bool) -> Color {
    match (bright, n) {
        (false, 0) => Color::Black,
        (false, 1) => Color::Red,
        (false, 2) => Color::Green,
        (false, 3) => Color::Yellow,
        (false, 4) => Color::Blue,
        (false, 5) => Color::Magenta,
        (false, 6) => Color::Cyan,
        (false, _) => Color::Gray,
        (true, 0) => Color::DarkGray,
        (true, 1) => Color::LightRed,
        (true, 2) => Color::LightGreen,
        (true, 3) => Color::LightYellow,
        (true, 4) => Color::LightBlue,
        (true, 5) => Color::LightMagenta,
        (true, 6) => Color::LightCyan,
        (true, _) => Color::White,
    }
}

fn param(params: &Params, idx: usize, default: usize) -> usize {
    params
        .iter()
        .nth(idx)
        .and_then(|p| p.first())
        .copied()
        .unwrap_or(default as u16) as usize
}

impl Perform for Screen {
    fn print(&mut self, c: char) {
        if self.cx >= self.cols {
            self.cx = 0;
            self.line_feed();
        }
        let cell = Cell {
            ch: c,
            style: self.style(),
        };
        let (x, y) = (self.cx, self.cy);
        self.set(x, y, cell);
        self.cx += 1;
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\r' => self.cx = 0,
            b'\n' | 0x0b | 0x0c => self.line_feed(),
            b'\x08' => self.cx = self.cx.saturating_sub(1),
            b'\t' => self.cx = ((self.cx / 8) + 1) * 8,
            _ => {}
        }
        self.cx = self.cx.min(self.cols.saturating_sub(1));
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, c: char) {
        if ignore {
            return;
        }
        let private = intermediates.first() == Some(&b'?');
        let n = param(params, 0, 1).max(1);
        match c {
            'A' => self.cy = self.cy.saturating_sub(n),
            'B' => self.cy = (self.cy + n).min(self.rows.saturating_sub(1)),
            'C' => self.cx = (self.cx + n).min(self.cols.saturating_sub(1)),
            'D' => self.cx = self.cx.saturating_sub(n),
            'E' => {
                self.cy = (self.cy + n).min(self.rows.saturating_sub(1));
                self.cx = 0;
            }
            'F' => {
                self.cy = self.cy.saturating_sub(n);
                self.cx = 0;
            }
            'G' | '`' => {
                self.cx = (param(params, 0, 1).saturating_sub(1)).min(self.cols.saturating_sub(1))
            }
            'H' | 'f' => {
                self.cy = (param(params, 0, 1).saturating_sub(1)).min(self.rows.saturating_sub(1));
                self.cx = (param(params, 1, 1).saturating_sub(1)).min(self.cols.saturating_sub(1));
            }
            'd' => {
                self.cy = (param(params, 0, 1).saturating_sub(1)).min(self.rows.saturating_sub(1))
            }
            'a' => self.cx = (self.cx + n).min(self.cols.saturating_sub(1)),
            'e' => self.cy = (self.cy + n).min(self.rows.saturating_sub(1)),
            'J' => match param(params, 0, 0) {
                0 => {
                    self.erase(self.cy, self.cx, self.cols);
                    for y in self.cy + 1..self.rows {
                        self.erase(y, 0, self.cols);
                    }
                }
                1 => {
                    for y in 0..self.cy {
                        self.erase(y, 0, self.cols);
                    }
                    self.erase(self.cy, 0, self.cx + 1);
                }
                _ => self.clear(),
            },
            'K' => match param(params, 0, 0) {
                0 => self.erase(self.cy, self.cx, self.cols),
                1 => self.erase(self.cy, 0, self.cx + 1),
                _ => self.erase(self.cy, 0, self.cols),
            },
            'X' => {
                let count = n;
                for x in self.cx..(self.cx + count).min(self.cols) {
                    self.set(x, self.cy, self.blank());
                }
            }
            '@' => {
                let count = n.min(self.cols.saturating_sub(self.cx));
                let blank = self.blank();
                for x in (self.cx + count..self.cols).rev() {
                    self.set(x, self.cy, self.cells[self.cy * self.cols + x - count]);
                }
                for x in self.cx..self.cx + count {
                    self.set(x, self.cy, blank);
                }
            }
            'P' => {
                let count = n.min(self.cols.saturating_sub(self.cx));
                let blank = self.blank();
                for x in self.cx..self.cols - count {
                    self.set(x, self.cy, self.cells[self.cy * self.cols + x + count]);
                }
                for x in self.cols - count..self.cols {
                    self.set(x, self.cy, blank);
                }
            }
            'L' => {
                let count = n.min(self.bottom.saturating_sub(self.cy));
                let blank = self.blank();
                for y in (self.cy + count..self.bottom).rev() {
                    for x in 0..self.cols {
                        self.set(x, y, self.cells[(y - count) * self.cols + x]);
                    }
                }
                for y in self.cy..self.cy + count {
                    for x in 0..self.cols {
                        self.set(x, y, blank);
                    }
                }
            }
            'M' => {
                let count = n.min(self.bottom.saturating_sub(self.cy));
                let blank = self.blank();
                for y in self.cy..self.bottom - count {
                    for x in 0..self.cols {
                        self.set(x, y, self.cells[(y + count) * self.cols + x]);
                    }
                }
                for y in self.bottom - count..self.bottom {
                    for x in 0..self.cols {
                        self.set(x, y, blank);
                    }
                }
            }
            'S' => self.scroll_up(n),
            'T' => self.scroll_down(n),
            'r' => {
                let new_top =
                    (param(params, 0, 1).saturating_sub(1)).min(self.rows.saturating_sub(1));
                let new_bottom = if params.iter().nth(1).is_some() {
                    (param(params, 1, self.rows as usize)).min(self.rows)
                } else {
                    self.rows
                };
                if new_bottom > new_top {
                    self.top = new_top;
                    self.bottom = new_bottom;
                    self.cy = self.cy.clamp(self.top, self.bottom - 1);
                }
            }
            'm' => self.sgr(params),
            's' => self.saved = (self.cx, self.cy),
            'u' => {
                self.cx = self.saved.0.min(self.cols.saturating_sub(1));
                self.cy = self.saved.1.min(self.rows.saturating_sub(1));
            }
            'n' => {
                if param(params, 0, 0) == 6 {
                    self.reply(&format!("\x1b[{};{}R", self.cy + 1, self.cx + 1));
                }
            }
            'c' => self.reply("\x1b[?62;1;6;9;15c"),
            'h' | 'l' if private => {
                // Alt screen, cursor visibility and mouse modes: the view is
                // transient, so clearing on alt-screen switches is enough.
                if params.iter().any(|p| p.first() == Some(&1049)) {
                    self.clear();
                    self.cx = 0;
                    self.cy = 0;
                }
            }
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, _intermediates: &[u8], ignore: bool, byte: u8) {
        if ignore {
            return;
        }
        match byte {
            b'7' => self.saved = (self.cx, self.cy),
            b'8' => {
                self.cx = self.saved.0.min(self.cols.saturating_sub(1));
                self.cy = self.saved.1.min(self.rows.saturating_sub(1));
            }
            b'c' => {
                self.clear();
                self.reset_style();
                self.cx = 0;
                self.cy = 0;
                self.top = 0;
                self.bottom = self.rows;
            }
            b'D' => self.line_feed(),
            b'M' => self.reverse_index(),
            _ => {}
        }
    }
}

/// A running embedded terminal session.
pub struct Session {
    master: RawFd,
    pid: libc::pid_t,
    writer: Arc<Mutex<File>>,
    rx: Receiver<Vec<u8>>,
    parser: Parser,
    screen: Screen,
    rows: u16,
    cols: u16,
    pub hint: String,
}

impl Session {
    /// Spawn a program on a PTY sized to the embedded rectangle.
    ///
    /// `stdin`/`stdout` are optional file redirections (used by fzf to read its
    /// candidates and write the selection); the UI still uses the PTY through
    /// `/dev/tty`.
    pub fn spawn(
        program: &str,
        args: &[&str],
        rows: u16,
        cols: u16,
        dir: &Path,
        stdin: Option<&Path>,
        stdout: Option<&Path>,
        env: &[(&str, &str)],
    ) -> Result<Self> {
        let mut winsize = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let mut master: libc::c_int = -1;
        let mut slave: libc::c_int = -1;
        if unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut winsize,
            )
        } != 0
        {
            return Err(anyhow!(
                "openpty failed: {}",
                std::io::Error::last_os_error()
            ));
        }

        let cwd = CString::new(dir.as_os_str().as_bytes())
            .map_err(|_| anyhow!("invalid working directory"))?;
        let prog = CString::new(program)
            .map_err(|_| anyhow!("invalid program name"))?;
        let arg_strings: Vec<CString> = args
            .iter()
            .map(|a| CString::new(*a).map_err(|_| anyhow!("invalid argument")))
            .collect::<Result<_>>()?;
        let mut argv: Vec<*const libc::c_char> = vec![prog.as_ptr()];
        argv.extend(arg_strings.iter().map(|a| a.as_ptr()));
        argv.push(std::ptr::null());
        let env_vars: Vec<(CString, CString)> = env
            .iter()
            .map(|(k, v)| Ok((CString::new(*k)?, CString::new(*v)?)))
            .collect::<Result<_>>()?;

        let input = match stdin {
            Some(path) => Some(
                File::open(path)
                    .with_context(|| format!("cannot read {}", path.display()))?,
            ),
            None => None,
        };
        let output = match stdout {
            Some(path) => Some(
                File::create(path)
                    .with_context(|| format!("cannot write {}", path.display()))?,
            ),
            None => None,
        };

        // Some launch contexts provide no usable TERM; TUI apps refuse to run there.
        let term_key = CString::new("TERM").unwrap();
        let term_value = CString::new("xterm-256color").unwrap();
        let set_term = std::env::var("TERM")
            .map(|v| v.trim().is_empty() || v == "dumb")
            .unwrap_or(true);
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            unsafe {
                libc::close(master);
                libc::close(slave);
            }
            return Err(anyhow!("fork failed: {}", std::io::Error::last_os_error()));
        }
        if pid == 0 {
            // Child: make the PTY slave our controlling terminal and exec.
            unsafe {
                libc::setsid();
                libc::ioctl(slave, libc::TIOCSCTTY as libc::c_ulong, 0);
                libc::dup2(slave, 0);
                libc::dup2(slave, 1);
                libc::dup2(slave, 2);
                if let Some(ref file) = input {
                    libc::dup2(file.as_raw_fd(), 0);
                }
                if let Some(ref file) = output {
                    libc::dup2(file.as_raw_fd(), 1);
                }
                if slave > 2 {
                    libc::close(slave);
                }
                libc::close(master);
                libc::chdir(cwd.as_ptr());
                if set_term {
                    libc::setenv(term_key.as_ptr(), term_value.as_ptr(), 1);
                }
                for (key, value) in &env_vars {
                    libc::setenv(key.as_ptr(), value.as_ptr(), 1);
                }
                libc::execvp(prog.as_ptr(), argv.as_ptr());
                libc::_exit(127);
            }
        }
        unsafe { libc::close(slave) };

        let read_fd = unsafe { libc::dup(master) };
        let write_fd = unsafe { libc::dup(master) };
        if read_fd < 0 || write_fd < 0 {
            unsafe { libc::close(master) };
            return Err(anyhow!("cannot duplicate PTY descriptor"));
        }

        let writer = Arc::new(Mutex::new(unsafe { File::from_raw_fd(write_fd) }));
        let screen = Screen::new(cols as usize, rows as usize, Arc::clone(&writer));

        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut file = unsafe { File::from_raw_fd(read_fd) };
            let mut buf = [0u8; 4096];
            loop {
                match file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break, // EIO on macOS once the child closes the slave
                }
            }
            let _ = tx.send(Vec::new()); // EOF marker
        });

        Ok(Self {
            master,
            pid,
            writer,
            rx,
            parser: Parser::new(),
            screen,
            rows,
            cols,
            hint: String::new(),
        })
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }

    /// Drain pending PTY output. Returns `false` when lazygit has exited.
    pub fn pump(&mut self) -> bool {
        loop {
            match self.rx.try_recv() {
                Ok(chunk) if chunk.is_empty() => return false,
                Ok(chunk) => self.parser.advance(&mut self.screen, &chunk),
                Err(_) => return true,
            }
        }
    }

    /// Forward a key press to lazygit.
    pub fn send_key(&self, key: crossterm::event::KeyEvent) -> std::io::Result<()> {
        let bytes = encode_key(key);
        if bytes.is_empty() {
            return Ok(());
        }
        let mut writer = self.writer.lock().unwrap();
        writer.write_all(&bytes)?;
        writer.flush()
    }

    /// Handle a terminal resize by resizing the PTY and the virtual screen.
    pub fn resize(&mut self, rows: u16, cols: u16) {
        if rows == self.rows && cols == self.cols {
            return;
        }
        let winsize = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        unsafe { libc::ioctl(self.master, libc::TIOCSWINSZ as libc::c_ulong, &winsize) };
        self.screen.resize(cols as usize, rows as usize);
        self.rows = rows;
        self.cols = cols;
    }

    /// Draw the virtual screen into `area`, with the rest of the frame cleared.
    pub fn draw(&self, frame: &mut Frame, area: Rect) {
        let full = frame.area();
        let buf = frame.buffer_mut();
        for y in 0..full.height {
            for x in 0..full.width {
                if let Some(cell) = buf.cell_mut((x, y)) {
                    cell.reset();
                }
            }
        }
        let w = area.width.min(self.cols as u16);
        let h = area.height.min(self.rows as u16);
        for y in 0..h {
            for x in 0..w {
                let cell = self.screen.cells[y as usize * self.screen.cols + x as usize];
                if let Some(target) = buf.cell_mut((area.x + x, area.y + y)) {
                    target.set_char(cell.ch);
                    target.set_style(cell.style);
                }
            }
        }
        if full.height > 0 {
            let hint = format!(" {} ", self.hint);
            let start = full.x + full.width.saturating_sub(hint.chars().count() as u16) / 2;
            let hint_style = Style::default().fg(Color::DarkGray);
            for (i, ch) in hint.chars().enumerate() {
                let x = start + i as u16;
                if x < full.x + full.width {
                    if let Some(cell) = buf.cell_mut((x, full.y + full.height - 1)) {
                        cell.set_char(ch).set_style(hint_style);
                    }
                }
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            let mut status = 0;
            match libc::waitpid(self.pid, &mut status, libc::WNOHANG) {
                0 => {
                    libc::kill(self.pid, libc::SIGTERM);
                    libc::waitpid(self.pid, &mut status, 0);
                }
                -1 => {} // already reaped
                _ => {}
            }
            libc::close(self.master);
        }
    }
}

/// Translate a crossterm key event into bytes understood by a terminal app.
fn encode_key(key: crossterm::event::KeyEvent) -> Vec<u8> {
    use crossterm::event::{KeyCode, KeyModifiers};

    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let mods = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);

    let mut out = Vec::new();
    let csi = |out: &mut Vec<u8>, last: u8, mods: u8| {
        if mods > 1 {
            out.extend_from_slice(format!("\x1b[1;{mods}{last}").as_bytes());
        } else {
            out.extend_from_slice(&[0x1b, b'[', last]);
        }
    };
    let tilde = |out: &mut Vec<u8>, num: u8, mods: u8| {
        if mods > 1 {
            out.extend_from_slice(format!("\x1b[{num};{mods}~").as_bytes());
        } else {
            out.extend_from_slice(format!("\x1b[{num}~").as_bytes());
        }
    };

    match key.code {
        KeyCode::Char(c) => {
            if alt {
                out.push(0x1b);
            }
            if ctrl && c.is_ascii() {
                let code = c as u8;
                let control = if code.is_ascii_lowercase() {
                    code - b'a' + 1
                } else if code.is_ascii_uppercase() {
                    code - b'A' + 1
                } else if (b'@'..=b'_').contains(&code) {
                    code - b'@'
                } else {
                    code
                };
                out.push(control);
            } else {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
        KeyCode::Enter => out.push(b'\r'),
        KeyCode::Tab => out.push(b'\t'),
        KeyCode::BackTab => out.extend_from_slice(b"\x1b[Z"),
        KeyCode::Backspace => out.push(0x7f),
        KeyCode::Esc => out.push(0x1b),
        KeyCode::Up => csi(&mut out, b'A', mods),
        KeyCode::Down => csi(&mut out, b'B', mods),
        KeyCode::Right => csi(&mut out, b'C', mods),
        KeyCode::Left => csi(&mut out, b'D', mods),
        KeyCode::Home => {
            if mods > 1 {
                out.extend_from_slice(format!("\x1b[1;{mods}H").as_bytes());
            } else {
                out.extend_from_slice(b"\x1b[H");
            }
        }
        KeyCode::End => {
            if mods > 1 {
                out.extend_from_slice(format!("\x1b[1;{mods}F").as_bytes());
            } else {
                out.extend_from_slice(b"\x1b[F");
            }
        }
        KeyCode::Insert => tilde(&mut out, 2, mods),
        KeyCode::Delete => tilde(&mut out, 3, mods),
        KeyCode::PageUp => tilde(&mut out, 5, mods),
        KeyCode::PageDown => tilde(&mut out, 6, mods),
        KeyCode::F(1) => out.extend_from_slice(b"\x1bOP"),
        KeyCode::F(2) => out.extend_from_slice(b"\x1bOQ"),
        KeyCode::F(3) => out.extend_from_slice(b"\x1bOR"),
        KeyCode::F(4) => out.extend_from_slice(b"\x1bOS"),
        KeyCode::F(n @ 5..=12) => {
            let num = match n {
                5 => 15,
                6 => 17,
                7 => 18,
                8 => 19,
                9 => 20,
                10 => 21,
                11 => 23,
                _ => 24,
            };
            tilde(&mut out, num, 1);
        }
        _ => {}
    }
    out
}
