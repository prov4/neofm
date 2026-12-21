use crate::embed;
use crate::fuzzy;
use crate::git;
use crate::ops;
use crate::pane::{Pane, Sort, SortKey};
use crate::theme::{Theme, ThemeName};
use crate::ui;
use anyhow::Result;
use crossterm::event::{
    poll, read, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, MouseEvent,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::{backend::CrosstermBackend, Terminal};
use std::collections::HashMap;
use std::io::Stdout;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Visual,
    Command,
    Search,
    Confirm,
    Help,
    SortMenu,
    OpenWith,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Delete,
    Yank,
    Change,
}

impl Operator {
    fn key(self) -> char {
        match self {
            Operator::Delete => 'd',
            Operator::Yank => 'y',
            Operator::Change => 'c',
        }
    }
}

#[derive(Default, Clone, Debug)]
pub struct Pending {
    pub count: Option<usize>,
    pub op: Option<Operator>,
    pub g: bool,
    pub mark: bool,
    pub mark_jump: bool,
    pub window: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MsgKind {
    Info,
    Error,
    Success,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmKind {
    Delete,
}

#[derive(Clone, Debug)]
pub struct Clipboard {
    paths: Vec<PathBuf>,
    cut: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenKind {
    View,
    Edit,
    System,
    Run,
}

#[derive(Clone, Debug)]
pub struct OpenOption {
    pub key: char,
    pub label: String,
    pub detail: String,
    pub kind: OpenKind,
}

#[derive(Clone, Debug)]
pub struct OpenMenu {
    pub path: PathBuf,
    pub filename: String,
    pub options: Vec<OpenOption>,
}

#[derive(Clone, Debug)]
pub enum ExternalAction {
    View { path: PathBuf, program: Option<String> },
    Edit { path: PathBuf, program: Option<String> },
    System { path: PathBuf },
    Run { path: PathBuf, program: String },
}

fn command_exists(name: &str) -> bool {
    if name.contains('/') {
        return Path::new(name).is_file();
    }
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(name).is_file()))
        .unwrap_or(false)
}

fn editor_command() -> String {
    for var in ["VISUAL", "EDITOR"] {
        if let Ok(value) = std::env::var(var) {
            if !value.trim().is_empty() {
                return value.trim().to_string();
            }
        }
    }
    for candidate in ["nvim", "vim", "vi", "nano", "code"] {
        if command_exists(candidate) {
            return candidate.to_string();
        }
    }
    "vi".to_string()
}

fn system_opener() -> &'static str {
    if cfg!(target_os = "macos") { "open" } else { "xdg-open" }
}

/// Copy text to the system clipboard using whatever helper is installed.
#[derive(Clone, Debug)]
struct Settings {
    theme: ThemeName,
    show_hidden: bool,
    sort: Sort,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeName::Nvim,
            show_hidden: false,
            sort: Sort::default(),
        }
    }
}

fn parse_bool(value: &str) -> bool {
    matches!(value.trim(), "1" | "true" | "yes" | "on")
        || value.trim().eq_ignore_ascii_case("true")
}

fn load_settings(path: &Path) -> Settings {
    let mut settings = Settings::default();
    let Ok(text) = std::fs::read_to_string(path) else {
        return settings;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "theme" => {
                if let Some(theme) = ThemeName::parse(value) {
                    settings.theme = theme;
                }
            }
            "show_hidden" => settings.show_hidden = parse_bool(value),
            "sort" => {
                if let Some(key) = value.chars().next().and_then(SortKey::from_char) {
                    settings.sort.key = key;
                }
            }
            "sort_reverse" => settings.sort.reverse = parse_bool(value),
            _ => {}
        }
    }
    settings
}

fn copy_to_clipboard(text: &str) -> bool {
    use std::io::Write;

    let candidates: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else {
        &[("wl-copy", &[]), ("xclip", &["-selection", "clipboard"])]
    };

    for (program, args) in candidates {
        if !command_exists(program) {
            continue;
        }
        let mut child = match Command::new(program)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(_) => continue,
        };
        if let Some(mut stdin) = child.stdin.take() {
            if stdin.write_all(text.as_bytes()).is_err() {
                let _ = child.kill();
                continue;
            }
        } // dropping stdin signals EOF so pbcopy/xclip can finish
        if child.wait().map(|status| status.success()).unwrap_or(false) {
            return true;
        }
    }
    false
}

pub struct App {
    pub panes: [Pane; 2],
    pub active: usize,
    pub mode: Mode,
    pub pending: Pending,
    pub visual_anchor: usize,
    pub input: Vec<char>,
    pub input_pos: usize,
    pub cmd_history: Vec<String>,
    pub cmd_idx: usize,
    pub message: Option<(String, MsgKind)>,
    pub marks: HashMap<char, PathBuf>,
    pub theme: Theme,
    pub sort: Sort,
    pub show_hidden: bool,
    pub undo_stack: Vec<ops::Op>,
    pub redo_stack: Vec<ops::Op>,
    pub clipboard: Clipboard,
    pub trash_dir: PathBuf,
    pub home: PathBuf,
    pub search_query: String,
    pub search_reverse: bool,
    pub pre_search_cursor: usize,
    pub prev_search_query: String,
    pub should_quit: bool,
    pub show_help: bool,
    pub sort_menu: bool,
    pub confirm: Option<(String, ConfirmKind)>,
    pub confirm_paths: Vec<PathBuf>,
    pub panes_rects: [ratatui::layout::Rect; 2],
    pub last_click: Option<(Instant, usize, usize)>,
    pub open_menu: Option<OpenMenu>,
    pub open_selected: usize,
    pub pending_external: Option<ExternalAction>,
    pub run_target: Option<PathBuf>,
    pub path_clipboard: Option<String>,
    pub config_path: PathBuf,
    pub lazygit: Option<embed::Session>,
    pub picker: Option<fuzzy::Picker>,
    pub git_repo: Option<git::Repo>,
    pub git_path: Option<PathBuf>,
    pub git_checked_at: Option<Instant>,
}

impl App {
    pub fn new() -> Result<Self> {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let cwd = std::env::current_dir().unwrap_or_else(|_| home.clone());
        let config_dir = dirs::data_local_dir()
            .unwrap_or_else(|| home.clone())
            .join("neofm");
        let trash_dir = config_dir.join("trash");
        let config_path = config_dir.join("config");
        let _ = std::fs::create_dir_all(&config_dir);

        let settings = load_settings(&config_path);
        let sort = settings.sort;
        let show_hidden = settings.show_hidden;

        let panes = [
            Pane::new(0, cwd, sort, show_hidden),
            Pane::new(1, home.clone(), sort, show_hidden),
        ];

        Ok(Self {
            panes,
            active: 0,
            mode: Mode::Normal,
            pending: Pending::default(),
            visual_anchor: 0,
            input: Vec::new(),
            input_pos: 0,
            cmd_history: Vec::new(),
            cmd_idx: 0,
            message: Some(("Welcome to neofm — press K or type :help".into(), MsgKind::Info)),
            marks: HashMap::new(),
            theme: Theme::get(settings.theme),
            sort,
            show_hidden,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            clipboard: Clipboard {
                paths: Vec::new(),
                cut: false,
            },
            trash_dir,
            home,
            search_query: String::new(),
            search_reverse: false,
            pre_search_cursor: 0,
            prev_search_query: String::new(),
            should_quit: false,
            show_help: false,
            sort_menu: false,
            confirm: None,
            confirm_paths: Vec::new(),
            panes_rects: [
                ratatui::layout::Rect::default(),
                ratatui::layout::Rect::default(),
            ],
            last_click: None,
            open_menu: None,
            open_selected: 0,
            pending_external: None,
            run_target: None,
            path_clipboard: None,
            config_path,
            lazygit: None,
            picker: None,
            git_repo: None,
            git_path: None,
            git_checked_at: None,
        })
    }

    pub fn run(&mut self, terminal: &mut Terminal<CrosstermBackend<Stdout>>) -> Result<()> {
        let tick = Duration::from_millis(80);
        terminal.clear()?;
        while !self.should_quit {
            let mut picker_done = false;
            if let Some(session) = self.lazygit.as_mut() {
                if !session.pump() {
                    self.close_lazygit();
                }
            } else if let Some(picker) = self.picker.as_mut() {
                if !picker.session.pump() {
                    picker_done = true;
                }
            }
            if picker_done {
                self.finish_picker();
            }
            let cwd = self.panes[self.active].tab().cwd.clone();
            let stale = self.git_path.as_ref() != Some(&cwd)
                || self
                    .git_checked_at
                    .map(|at| at.elapsed() > Duration::from_secs(2))
                    .unwrap_or(true);
            if stale {
                self.git_repo = git::repo_for(&cwd);
                self.git_path = Some(cwd);
                self.git_checked_at = Some(Instant::now());
            }
            // Run queued external commands here, before `poll` can `continue`:
            // picker selections are produced by the pump above, not by a key event.
            if self.lazygit.is_none() && self.picker.is_none() {
                if let Some(action) = self.pending_external.take() {
                    self.execute_external(terminal, action)?;
                    terminal.clear()?;
                }
            }
            terminal.draw(|f| ui::draw(f, self))?;
            if !poll(tick)? {
                continue;
            }
            match read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    if let Some(session) = self.lazygit.as_mut() {
                        if session.send_key(key).is_err() {
                            self.close_lazygit();
                        }
                    } else if let Some(picker) = self.picker.as_mut() {
                        if picker.session.send_key(key).is_err() {
                            picker_done = true;
                        }
                    } else {
                        self.on_key(key);
                    }
                }
                Event::Mouse(mouse) => {
                    if self.lazygit.is_none() && self.picker.is_none() {
                        self.on_mouse(mouse);
                    }
                }
                Event::Resize(width, height) => {
                    let area = embed::embedded_area(width, height);
                    if let Some(session) = self.lazygit.as_mut() {
                        session.resize(area.height, area.width);
                    } else if let Some(picker) = self.picker.as_mut() {
                        picker.session.resize(area.height, area.width);
                    }
                }
                _ => {}
            }
            if picker_done {
                self.finish_picker();
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------
    // Input dispatch
    // ------------------------------------------------------------------

    fn on_key(&mut self, key: KeyEvent) {
        let code = key.code;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match self.mode {
            Mode::Normal => self.normal_key(code, ctrl),
            Mode::Visual => self.visual_key(code, ctrl),
            Mode::Command => self.line_key(code, ctrl, true),
            Mode::Search => self.line_key(code, ctrl, false),
            Mode::Confirm => self.confirm_key(code),
            Mode::Help => {
                self.show_help = false;
                self.mode = Mode::Normal;
            }
            Mode::SortMenu => self.sort_menu_key(code),
            Mode::OpenWith => self.open_menu_key(code),
        }
    }

    fn normal_key(&mut self, code: KeyCode, ctrl: bool) {
        if self.pending.mark {
            self.pending.mark = false;
            if let KeyCode::Char(c) = code {
                self.set_mark(c);
            }
            return;
        }
        if self.pending.mark_jump {
            self.pending.mark_jump = false;
            if let KeyCode::Char(c) = code {
                self.jump_mark(c);
            }
            return;
        }
        if self.pending.window {
            self.pending.window = false;
            match code {
                KeyCode::Char('h') => self.set_active(0),
                KeyCode::Char('l') => self.set_active(1),
                _ => {}
            }
            return;
        }

        if ctrl {
            match code {
                KeyCode::Char('w') => {
                    self.pending.window = true;
                    return;
                }
                KeyCode::Char('d') => {
                    self.half_page(1);
                    return;
                }
                KeyCode::Char('u') => {
                    self.half_page(-1);
                    return;
                }
                KeyCode::Char('f') => {
                    self.full_page(1);
                    return;
                }
                KeyCode::Char('b') => {
                    self.full_page(-1);
                    return;
                }
                KeyCode::Char('o') => {
                    self.history_back();
                    return;
                }
                KeyCode::Char('i') => {
                    self.history_forward();
                    return;
                }
                KeyCode::Char('r') => {
                    self.do_redo();
                    return;
                }
                KeyCode::Char('g') => {
                    self.open_lazygit();
                    return;
                }
                _ => {}
            }
        }

        if let KeyCode::Char(c) = code {
            if c.is_ascii_digit() {
                let digit = c.to_digit(10).unwrap() as usize;
                self.pending.count = Some(
                    self.pending
                        .count
                        .unwrap_or(0)
                        .saturating_mul(10)
                        .saturating_add(digit),
                );
                return;
            }
        }

        if let Some(op) = self.pending.op {
            self.operator_key(op, code);
            return;
        }
        if self.pending.g {
            self.pending.g = false;
            match code {
                KeyCode::Char('g') => self.cursor_to(0),
                KeyCode::Char('t') => {
                    self.panes[self.active].next_tab();
                    self.clear_message();
                }
                KeyCode::Char('T') => {
                    self.panes[self.active].prev_tab();
                    self.clear_message();
                }
                KeyCode::Char('l') => self.open_lazygit(),
                _ => {}
            }
            return;
        }

        match code {
            KeyCode::Esc => self.pending = Pending::default(),
            KeyCode::Tab => self.toggle_active(),
            KeyCode::Enter | KeyCode::Char('l') => self.open_current(),
            KeyCode::Char('o') => self.open_with_menu(),
            KeyCode::Char('x') => self.extract_current(),
            KeyCode::Char('f') => self.open_fuzzy_find(),
            KeyCode::Char('F') => self.begin_command("grep "),
            KeyCode::Char('h') | KeyCode::Char('-') => self.go_parent(),
            KeyCode::Char('j') => {
                let n = self.take_count();
                self.move_cursor(n as isize);
            }
            KeyCode::Char('k') => {
                let n = self.take_count();
                self.move_cursor(-(n as isize));
            }
            KeyCode::Char('G') | KeyCode::Char('$') => self.cursor_end(),
            KeyCode::Char('0') => self.cursor_to(0),
            KeyCode::Char('d') => self.pending.op = Some(Operator::Delete),
            KeyCode::Char('y') => self.pending.op = Some(Operator::Yank),
            KeyCode::Char('Y') => self.yank_path(),
            KeyCode::Char('c') => self.pending.op = Some(Operator::Change),
            KeyCode::Char('p') => self.paste(false),
            KeyCode::Char('P') => self.paste(true),
            KeyCode::Char('u') => self.do_undo(),
            KeyCode::Char('v') => self.enter_visual(),
            KeyCode::Char('V') => self.select_all(),
            KeyCode::Char('/') => self.start_search(false),
            KeyCode::Char('?') => self.start_search(true),
            KeyCode::Char('n') => self.search_next(1),
            KeyCode::Char('N') => self.search_next(-1),
            KeyCode::Char('m') => self.pending.mark = true,
            KeyCode::Char('\'') | KeyCode::Char('`') => self.pending.mark_jump = true,
            KeyCode::Char('g') => self.pending.g = true,
            KeyCode::Char('s') => {
                self.sort_menu = true;
                self.mode = Mode::SortMenu;
            }
            KeyCode::Char('R') => self.begin_command("rename "),
            KeyCode::Char('a') => self.begin_command("touch "),
            KeyCode::Char('A') => self.begin_command("mkdir "),
            KeyCode::Char('.') => self.toggle_hidden(),
            KeyCode::Char('T') => self.cycle_theme(),
            KeyCode::Char('q') => self.request_quit(),
            KeyCode::Char(':') => self.begin_command(""),
            KeyCode::Char('~') => self.go_home(),
            KeyCode::Char('H') => self.history_back(),
            KeyCode::Char('L') => self.history_forward(),
            KeyCode::Char('K') | KeyCode::F(1) => self.open_help(),
            _ => {}
        }
    }

    fn visual_key(&mut self, code: KeyCode, ctrl: bool) {
        if ctrl {
            match code {
                KeyCode::Char('d') => {
                    self.half_page(1);
                    return;
                }
                KeyCode::Char('u') => {
                    self.half_page(-1);
                    return;
                }
                _ => {}
            }
        }
        match code {
            KeyCode::Esc => {
                self.mode = Mode::Normal;
                self.clear_message();
            }
            KeyCode::Char('d') | KeyCode::Char('y') | KeyCode::Char('c') => {
                let op = match code {
                    KeyCode::Char('d') => Operator::Delete,
                    KeyCode::Char('y') => Operator::Yank,
                    _ => Operator::Change,
                };
                let anchor = self.visual_anchor;
                let cursor = self.panes[self.active].tab().cursor;
                let (start, end) = (anchor.min(cursor), anchor.max(cursor));
                let paths = {
                    let tab = self.panes[self.active].tab();
                    tab.entries[start..=end]
                        .iter()
                        .filter(|e| !e.is_parent())
                        .map(|e| e.path.clone())
                        .collect()
                };
                self.mode = Mode::Normal;
                self.apply_operator(op, paths);
            }
            KeyCode::Char('V') => {
                self.panes[self.active].tab_mut().select_all();
                self.mode = Mode::Normal;
                self.msg("Selected all entries", MsgKind::Success);
            }
            KeyCode::Char('j') => {
                let n = self.take_count();
                self.move_cursor(n as isize);
            }
            KeyCode::Char('k') => {
                let n = self.take_count();
                self.move_cursor(-(n as isize));
            }
            KeyCode::Char('g') => {
                if self.pending.g {
                    self.pending.g = false;
                    self.cursor_to(0);
                } else {
                    self.pending.g = true;
                }
            }
            KeyCode::Char('G') | KeyCode::Char('$') => self.cursor_end(),
            KeyCode::Char('0') => self.cursor_to(0),
            _ => {}
        }
    }

    fn line_key(&mut self, code: KeyCode, ctrl: bool, command: bool) {
        match code {
            KeyCode::Esc => {
                if command {
                    self.input.clear();
                    self.input_pos = 0;
                } else {
                    let height = self.panes[self.active].view_height;
                    self.panes[self.active]
                        .tab_mut()
                        .cursor_to(self.pre_search_cursor, height);
                    self.search_query = self.prev_search_query.clone();
                }
                self.mode = Mode::Normal;
                self.clear_message();
            }
            KeyCode::Enter => {
                let text: String = self.input.iter().collect();
                self.mode = Mode::Normal;
                if command {
                    self.execute_command(&text);
                } else {
                    self.search_query = text.trim().to_string();
                    self.msg(
                        format!("Search: {}", self.search_query),
                        MsgKind::Info,
                    );
                }
            }
            KeyCode::Backspace => {
                if self.input_pos > 0 {
                    self.input_pos -= 1;
                    self.input.remove(self.input_pos);
                }
                if !command {
                    self.live_search();
                }
            }
            KeyCode::Delete => {
                if self.input_pos < self.input.len() {
                    self.input.remove(self.input_pos);
                }
                if !command {
                    self.live_search();
                }
            }
            KeyCode::Left => self.input_pos = self.input_pos.saturating_sub(1),
            KeyCode::Right => self.input_pos = (self.input_pos + 1).min(self.input.len()),
            KeyCode::Home => self.input_pos = 0,
            KeyCode::End => self.input_pos = self.input.len(),
            KeyCode::Up if command => self.history_move(-1),
            KeyCode::Down if command => self.history_move(1),
            KeyCode::Char(c) if !ctrl && !c.is_control() => {
                self.input.insert(self.input_pos, c);
                self.input_pos += 1;
                if !command {
                    self.live_search();
                }
            }
            _ => {}
        }
    }

    fn confirm_key(&mut self, code: KeyCode) {
        let confirmed = matches!(code, KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter);
        let kind = self.confirm.as_ref().map(|(_, k)| *k);
        self.confirm = None;
        self.mode = Mode::Normal;
        if !confirmed {
            self.msg("Cancelled", MsgKind::Info);
            return;
        }
        match kind {
            Some(ConfirmKind::Delete) => {
                let paths = std::mem::take(&mut self.confirm_paths);
                match ops::delete_sources(&paths, &self.trash_dir, &mut self.undo_stack) {
                    Ok(n) => {
                        self.refresh_all();
                        self.msg(format!("Deleted {n} item(s) to trash (u to undo)"), MsgKind::Success);
                    }
                    Err(e) => self.msg(format!("Delete failed: {e}"), MsgKind::Error),
                }
            }
            None => {}
        }
    }

    fn sort_menu_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.sort_menu = false;
                self.mode = Mode::Normal;
            }
            KeyCode::Char('r') => {
                self.sort.reverse = !self.sort.reverse;
                self.apply_sort();
                self.sort_menu = false;
                self.mode = Mode::Normal;
            }
            KeyCode::Char(c) => {
                if let Some(key) = SortKey::from_char(c) {
                    self.sort.key = key;
                    self.apply_sort();
                }
                self.sort_menu = false;
                self.mode = Mode::Normal;
            }
            _ => {}
        }
    }

    fn on_mouse(&mut self, mouse: MouseEvent) {
        use crossterm::event::MouseEventKind;
        let pane_idx = if mouse.column >= self.panes_rects[1].x {
            1
        } else {
            0
        };
        let rect = self.panes_rects[pane_idx];
        // Row 0 of the pane body is the column header.
        let rel = mouse.row.saturating_sub(rect.y + 2) as usize;
        let height = self.panes[pane_idx].view_height.max(1);

        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.set_active(pane_idx);
                self.panes[pane_idx].tab_mut().move_cursor(-3, height);
            }
            MouseEventKind::ScrollDown => {
                self.set_active(pane_idx);
                self.panes[pane_idx].tab_mut().move_cursor(3, height);
            }
            MouseEventKind::Down(crossterm::event::MouseButton::Left) => {
                self.set_active(pane_idx);
                let scroll = self.panes[pane_idx].tab().scroll;
                let target = scroll + rel;
                if target < self.panes[pane_idx].tab().entries.len() {
                    let now = Instant::now();
                    let is_double = self
                        .last_click
                        .map(|(t, p, r)| t.elapsed() < Duration::from_millis(400) && p == pane_idx && r == target)
                        .unwrap_or(false);
                    self.panes[pane_idx].tab_mut().cursor_to(target, height);
                    if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                        self.panes[pane_idx].tab_mut().toggle_select();
                    } else if is_double {
                        self.open_current();
                        self.last_click = None;
                        return;
                    }
                    self.last_click = Some((now, pane_idx, target));
                }
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------------
    // Operators / actions
    // ------------------------------------------------------------------

    fn operator_key(&mut self, op: Operator, code: KeyCode) {
        // yP = yank the path (mnemonic: yank Path).
        if op == Operator::Yank && code == KeyCode::Char('P') {
            self.pending = Pending::default();
            self.yank_path();
            return;
        }
        // Support dgg / ygg / cgg.
        if code == KeyCode::Char('g') && !self.pending.g {
            self.pending.g = true;
            return;
        }
        self.pending.g = false;
        let count = self.take_count();
        self.pending.op = None;

        let (cursor, len) = {
            let tab = self.panes[self.active].tab();
            (tab.cursor, tab.entries.len())
        };
        if len == 0 {
            return;
        }
        let last = len - 1;
        let target = match code {
            KeyCode::Char(c) if c == op.key() => cursor,
            KeyCode::Char('g') => 0,
            KeyCode::Char('G') | KeyCode::Char('$') => last,
            KeyCode::Char('0') => 0,
            KeyCode::Char('j') => cursor.saturating_add(count).min(last),
            KeyCode::Char('k') => cursor.saturating_sub(count),
            _ => {
                self.msg("Unsupported motion for operator", MsgKind::Error);
                return;
            }
        };
        let (start, end) = (cursor.min(target), cursor.max(target));
        let paths = {
            let tab = self.panes[self.active].tab();
            tab.entries[start..=end]
                .iter()
                .filter(|e| !e.is_parent())
                .map(|e| e.path.clone())
                .collect()
        };
        self.apply_operator(op, paths);
    }

    fn apply_operator(&mut self, op: Operator, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            self.msg("Nothing to operate on", MsgKind::Error);
            return;
        }
        let n = paths.len();
        match op {
            Operator::Yank => {
                self.clipboard = Clipboard { paths, cut: false };
                self.msg(format!("Yanked {n} item(s)"), MsgKind::Success);
            }
            Operator::Change => {
                self.clipboard = Clipboard { paths, cut: true };
                self.msg(format!("Cut {n} item(s)"), MsgKind::Success);
            }
            Operator::Delete => {
                self.confirm_paths = paths;
                self.confirm = Some((
                    format!("Delete {n} item(s) to trash? [y/N]"),
                    ConfirmKind::Delete,
                ));
                self.mode = Mode::Confirm;
            }
        }
        self.panes[self.active].tab_mut().clear_select();
    }

    fn paste(&mut self, to_parent: bool) {
        if self.clipboard.paths.is_empty() {
            self.msg("Clipboard is empty (yank with yy, cut with cc)", MsgKind::Error);
            return;
        }
        let dest = if to_parent {
            self.panes[self.active]
                .tab()
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.panes[self.active].tab().cwd.clone())
        } else {
            self.panes[self.active].tab().cwd.clone()
        };
        let sources = self.clipboard.paths.clone();
        let cut = self.clipboard.cut;
        let result = if cut {
            ops::move_sources(&sources, &dest, &mut self.undo_stack)
        } else {
            ops::copy_sources(&sources, &dest, &mut self.undo_stack)
        };
        match result {
            Ok(n) => {
                self.clipboard.paths.clear();
                // The source pane may be different from the destination (e.g. cc on
                // the left pane, p on the right), so refresh every pane/tab.
                self.refresh_all();
                self.msg(
                    format!("{} {n} item(s) (u to undo)", if cut { "Moved" } else { "Copied" }),
                    MsgKind::Success,
                );
            }
            Err(e) => self.msg(format!("Paste failed: {e}"), MsgKind::Error),
        }
    }

    fn do_undo(&mut self) {
        match ops::undo_last(&mut self.undo_stack, &mut self.redo_stack) {
            Ok(0) => self.msg("Nothing to undo", MsgKind::Info),
            Ok(_) => {
                self.refresh_all();
                self.msg("Undid last operation (<C-r> to redo)", MsgKind::Success);
            }
            Err(e) => self.msg(format!("Undo failed: {e}"), MsgKind::Error),
        }
    }

    fn do_redo(&mut self) {
        match ops::redo_last(&mut self.undo_stack, &mut self.redo_stack) {
            Ok(0) => self.msg("Nothing to redo", MsgKind::Info),
            Ok(_) => {
                self.refresh_all();
                self.msg("Redid operation", MsgKind::Success);
            }
            Err(e) => self.msg(format!("Redo failed: {e}"), MsgKind::Error),
        }
    }

    /// Copy the absolute path(s) under the cursor (or the selection) to the clipboard.
    fn yank_path(&mut self) {
        let paths = self.panes[self.active].tab().selected_or_current();
        if paths.is_empty() {
            self.msg("Nothing to yank", MsgKind::Error);
            return;
        }
        let text = paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("\n");
        let n = paths.len();
        self.path_clipboard = Some(text.clone());
        if copy_to_clipboard(&text) {
            self.msg(
                format!("Copied {n} path(s) to clipboard: {}", paths[0].display()),
                MsgKind::Success,
            );
        } else {
            self.msg(
                format!("No system clipboard helper found; path stored internally: {}", paths[0].display()),
                MsgKind::Info,
            );
        }
    }

    fn open_with_menu(&mut self) {
        let entry = {
            self.panes[self.active].tab().current().cloned()
        };
        let Some(entry) = entry else {
            return;
        };
        if entry.is_dir {
            self.open_current();
            return;
        }

        let mut options = Vec::new();
        if command_exists("bat") {
            options.push(OpenOption {
                key: '1',
                label: "View with bat".into(),
                detail: "syntax-highlighted pager".into(),
                kind: OpenKind::View,
            });
        } else if command_exists("less") {
            options.push(OpenOption {
                key: '1',
                label: "View with less".into(),
                detail: "plain-text pager".into(),
                kind: OpenKind::View,
            });
        }
        let editor = editor_command();
        options.push(OpenOption {
            key: char::from(b'1' + options.len() as u8),
            label: "Open in editor".into(),
            detail: editor,
            kind: OpenKind::Edit,
        });
        options.push(OpenOption {
            key: char::from(b'1' + options.len() as u8),
            label: "Open with system default".into(),
            detail: system_opener().into(),
            kind: OpenKind::System,
        });
        options.push(OpenOption {
            key: char::from(b'1' + options.len() as u8),
            label: "Custom command...".into(),
            detail: ":run <command> (use {} for file position)".into(),
            kind: OpenKind::Run,
        });

        self.open_menu = Some(OpenMenu {
            path: entry.path,
            filename: entry.name,
            options,
        });
        self.open_selected = 0;
        self.mode = Mode::OpenWith;
    }

    fn open_menu_key(&mut self, code: KeyCode) {
        let len = self.open_menu.as_ref().map(|m| m.options.len()).unwrap_or(0);
        match code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.open_menu = None;
                self.mode = Mode::Normal;
                self.clear_message();
            }
            KeyCode::Char('j') if len > 0 => self.open_selected = (self.open_selected + 1) % len,
            KeyCode::Char('k') if len > 0 => {
                self.open_selected = (self.open_selected + len - 1) % len
            }
            KeyCode::Enter => self.choose_open_option(self.open_selected),
            KeyCode::Char(c) if c.is_ascii_digit() && c != '0' => {
                let idx = c as usize - '0' as usize - 1;
                if idx < len {
                    self.choose_open_option(idx);
                }
            }
            _ => {}
        }
    }

    fn choose_open_option(&mut self, idx: usize) {
        let Some(menu) = self.open_menu.take() else {
            self.mode = Mode::Normal;
            return;
        };
        self.mode = Mode::Normal;
        if idx >= menu.options.len() {
            return;
        }
        match menu.options[idx].kind {
            OpenKind::View => {
                self.pending_external = Some(ExternalAction::View {
                    path: menu.path,
                    program: None,
                });
            }
            OpenKind::Edit => {
                self.pending_external = Some(ExternalAction::Edit {
                    path: menu.path,
                    program: None,
                });
            }
            OpenKind::System => {
                self.pending_external = Some(ExternalAction::System { path: menu.path });
            }
            OpenKind::Run => {
                self.run_target = Some(menu.path);
                self.begin_command("run ");
            }
        }
    }

    fn execute_external(
        &mut self,
        terminal: &mut Terminal<CrosstermBackend<Stdout>>,
        action: ExternalAction,
    ) -> Result<()> {
        disable_raw_mode()?;
        execute!(
            terminal.backend_mut(),
            LeaveAlternateScreen,
            DisableMouseCapture
        )?;
        terminal.show_cursor()?;

        let result = self.run_external_command(&action);

        terminal.hide_cursor()?;
        enable_raw_mode()?;
        execute!(
            terminal.backend_mut(),
            EnterAlternateScreen,
            EnableMouseCapture
        )?;

        match result {
            Ok(status) if status.success() => {
                self.msg("External command finished", MsgKind::Success);
            }
            Ok(status) => self.msg(format!("Command exited: {status}"), MsgKind::Error),
            Err(e) => self.msg(format!("Cannot run command: {e}"), MsgKind::Error),
        }
        Ok(())
    }

    fn run_external_command(&self, action: &ExternalAction) -> Result<ExitStatus> {
        let (path, program) = match action {
            ExternalAction::View { path, program } => (
                path,
                program.clone().unwrap_or_else(|| {
                    if command_exists("bat") {
                        "bat".to_string()
                    } else {
                        "less".to_string()
                    }
                }),
            ),
            ExternalAction::Edit { path, program } => {
                (path, program.clone().unwrap_or_else(editor_command))
            }
            ExternalAction::System { path } => (path, system_opener().to_string()),
            ExternalAction::Run { path, program } => (path, program.clone()),
        };

        let mut parts = program.split_whitespace();
        let prog = parts
            .next()
            .ok_or_else(|| anyhow::anyhow!("empty command"))?;
        let mut cmd = Command::new(prog);
        let mut used_placeholder = false;
        for arg in parts {
            if arg == "{}" {
                cmd.arg(path);
                used_placeholder = true;
            } else {
                cmd.arg(arg);
            }
        }
        if !used_placeholder {
            cmd.arg(path);
        }
        Ok(cmd.status()?)
    }

    fn open_current(&mut self) {
        let entry = {
            let tab = self.panes[self.active].tab();
            tab.current().cloned()
        };
        let Some(entry) = entry else {
            return;
        };
        if entry.is_dir {
            let path = entry.path.clone();
            self.panes[self.active].tab_mut().set_cwd(path.clone());
            self.msg(format!("{}", path.display()), MsgKind::Info);
        } else {
            let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
            match Command::new(opener).arg(&entry.path).spawn() {
                Ok(_) => self.msg(format!("Opened {}", entry.name), MsgKind::Info),
                Err(e) => self.msg(format!("Cannot open {}: {e}", entry.name), MsgKind::Error),
            }
        }
    }

    fn go_parent(&mut self) {
        let parent = self.panes[self.active].tab().parent().map(Path::to_path_buf);
        let Some(parent) = parent else {
            self.msg("Already at root", MsgKind::Info);
            return;
        };
        self.panes[self.active].tab_mut().set_cwd(parent.clone());
        self.msg(format!("{}", parent.display()), MsgKind::Info);
    }

    fn go_home(&mut self) {
        let home = self.home.clone();
        self.panes[self.active].tab_mut().set_cwd(home.clone());
        self.msg(format!("{}", home.display()), MsgKind::Info);
    }

    fn history_back(&mut self) {
        if !self.panes[self.active].tab_mut().go_back() {
            self.msg("At start of jumplist", MsgKind::Info);
        }
    }

    fn history_forward(&mut self) {
        if !self.panes[self.active].tab_mut().go_forward() {
            self.msg("At end of jumplist", MsgKind::Info);
        }
    }

    fn enter_visual(&mut self) {
        self.visual_anchor = self.panes[self.active].tab().cursor;
        self.mode = Mode::Visual;
        self.msg("Visual selection — hjkl to extend, d/y/c to operate", MsgKind::Info);
    }

    fn select_all(&mut self) {
        self.panes[self.active].tab_mut().select_all();
        self.msg("Selected all entries", MsgKind::Success);
    }

    fn start_search(&mut self, reverse: bool) {
        self.pre_search_cursor = self.panes[self.active].tab().cursor;
        self.prev_search_query = self.search_query.clone();
        self.search_reverse = reverse;
        self.input.clear();
        self.input_pos = 0;
        self.mode = Mode::Search;
    }

    fn live_search(&mut self) {
        let query: String = self.input.iter().collect();
        self.search_query = query.clone();
        let (from, height) = {
            let tab = self.panes[self.active].tab();
            (tab.cursor, self.panes[self.active].view_height)
        };
        if let Some(idx) = self.panes[self.active]
            .tab()
            .find_match(&query, from, self.search_reverse)
        {
            self.panes[self.active].tab_mut().cursor_to(idx, height);
        }
    }

    fn search_next(&mut self, direction: isize) {
        if self.search_query.is_empty() {
            self.msg("No active search", MsgKind::Info);
            return;
        }
        let (cursor, len, height) = {
            let tab = self.panes[self.active].tab();
            (tab.cursor, tab.entries.len(), self.panes[self.active].view_height)
        };
        if len == 0 {
            return;
        }
        let reverse = direction < 0;
        let start = if reverse {
            (cursor + len - 1) % len
        } else {
            (cursor + 1) % len
        };
        match self.panes[self.active]
            .tab()
            .find_match(&self.search_query, start, reverse)
        {
            Some(idx) => {
                self.panes[self.active].tab_mut().cursor_to(idx, height);
                self.msg(format!("Search: {}", self.search_query), MsgKind::Info);
            }
            None => self.msg("Pattern not found", MsgKind::Error),
        }
    }

    fn set_mark(&mut self, c: char) {
        if !c.is_ascii_alphanumeric() {
            self.msg("Mark must be a letter or digit", MsgKind::Error);
            return;
        }
        if let Some(path) = self.panes[self.active].tab().current_path() {
            self.marks.insert(c, path.clone());
            self.msg(format!("Mark '{c} -> {}", path.display()), MsgKind::Success);
        }
    }

    fn jump_mark(&mut self, c: char) {
        let Some(path) = self.marks.get(&c).cloned() else {
            self.msg(format!("Mark '{c} not set"), MsgKind::Error);
            return;
        };
        self.navigate_to(&path);
        self.msg(format!("Jumped to mark '{c}: {}", path.display()), MsgKind::Success);
    }

    fn navigate_to(&mut self, path: &Path) {
        let is_dir = path.is_dir();
        let target = if is_dir {
            path.to_path_buf()
        } else {
            path.parent().map(Path::to_path_buf).unwrap_or_else(|| self.home.clone())
        };
        self.panes[self.active].tab_mut().set_cwd(target);
        if !is_dir {
            let height = self.panes[self.active].view_height;
            if let Some(idx) = self.panes[self.active]
                .tab()
                .entries
                .iter()
                .position(|e| &e.path == path)
            {
                self.panes[self.active].tab_mut().cursor_to(idx, height);
            }
        }
    }

    fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
        for pane in &mut self.panes {
            for tab in &mut pane.tabs {
                tab.show_hidden = self.show_hidden;
                tab.reload();
            }
        }
        self.save_settings();
        self.msg(
            format!("Hidden files {}", if self.show_hidden { "shown" } else { "hidden" }),
            MsgKind::Info,
        );
    }

    fn cycle_theme(&mut self) {
        self.set_theme(self.theme.name.next());
    }

    fn set_theme(&mut self, name: ThemeName) {
        self.theme = Theme::get(name);
        self.save_settings();
        self.msg(format!("Theme: {}", name.label()), MsgKind::Success);
    }

    fn apply_sort(&mut self) {
        for pane in &mut self.panes {
            for tab in &mut pane.tabs {
                tab.set_sort(self.sort);
            }
        }
        self.save_settings();
        self.msg(
            format!(
                "Sort: {} ({})",
                self.sort.key.label(),
                if self.sort.reverse { "desc" } else { "asc" }
            ),
            MsgKind::Success,
        );
    }

    fn half_page(&mut self, dir: isize) {
        let n = (self.panes[self.active].view_height / 2).max(1) as isize;
        self.move_cursor(n * dir);
    }

    fn full_page(&mut self, dir: isize) {
        let n = self.panes[self.active].view_height.max(1) as isize;
        self.move_cursor(n * dir);
    }

    fn move_cursor(&mut self, delta: isize) {
        let height = self.panes[self.active].view_height;
        self.panes[self.active].tab_mut().move_cursor(delta, height);
    }

    fn cursor_to(&mut self, idx: usize) {
        let height = self.panes[self.active].view_height;
        self.panes[self.active].tab_mut().cursor_to(idx, height);
    }

    fn cursor_end(&mut self) {
        let len = self.panes[self.active].tab().entries.len();
        if len > 0 {
            self.cursor_to(len - 1);
        }
    }

    fn take_count(&mut self) -> usize {
        self.pending.count.take().unwrap_or(1)
    }

    fn set_active(&mut self, idx: usize) {
        if idx < 2 && self.active != idx {
            self.active = idx;
            self.pending = Pending::default();
        }
    }

    fn toggle_active(&mut self) {
        self.set_active(1 - self.active);
    }

    fn request_quit(&mut self) {
        self.should_quit = true;
    }

    fn open_help(&mut self) {
        self.show_help = true;
        self.mode = Mode::Help;
    }

    /// Open lazygit inside neofm, rooted at the active pane's directory.
    fn open_lazygit(&mut self) {
        if self.lazygit.is_some() || self.picker.is_some() {
            return;
        }
        if !command_exists("lazygit") {
            self.msg("lazygit not found on PATH", MsgKind::Error);
            return;
        }
        let cwd = self.panes[self.active].tab().cwd.clone();
        let (width, height) = crossterm::terminal::size().unwrap_or((80, 24));
        let area = embed::embedded_area(width, height);
        match embed::Session::spawn(
            "lazygit",
            &[],
            area.height,
            area.width,
            &cwd,
            None,
            None,
            &[],
        )
        .map(|s| s.with_hint("q: quit · returns to neofm"))
        {
            Ok(session) => {
                self.lazygit = Some(session);
                self.clear_message();
            }
            Err(e) => self.msg(format!("cannot start lazygit: {e}"), MsgKind::Error),
        }
    }

    fn close_lazygit(&mut self) {
        self.lazygit = None;
        self.refresh_all();
        self.clear_message();
    }

    fn embedded_size() -> (u16, u16) {
        let (width, height) = crossterm::terminal::size().unwrap_or((80, 24));
        let area = embed::embedded_area(width, height);
        (area.height, area.width)
    }

    /// Open an embedded fzf picker over the files in the active directory.
    fn open_fuzzy_find(&mut self) {
        if self.lazygit.is_some() || self.picker.is_some() {
            return;
        }
        if !command_exists("fzf") {
            self.msg("fzf not found on PATH", MsgKind::Error);
            return;
        }
        let cwd = self.panes[self.active].tab().cwd.clone();
        let (rows, cols) = Self::embedded_size();
        match fuzzy::find_files(&cwd, rows, cols, self.show_hidden) {
            Ok(picker) => {
                self.picker = Some(picker);
                self.clear_message();
            }
            Err(e) => self.msg(format!("fuzzy find: {e}"), MsgKind::Error),
        }
    }

    /// Open an embedded rg+fzf picker for file contents.
    fn open_grep(&mut self, pattern: &str) {
        if self.lazygit.is_some() || self.picker.is_some() {
            return;
        }
        let pattern = pattern.trim();
        if pattern.is_empty() {
            self.begin_command("grep ");
            return;
        }
        for tool in ["fzf", "rg"] {
            if !command_exists(tool) {
                self.msg(format!("{tool} not found on PATH"), MsgKind::Error);
                return;
            }
        }
        let cwd = self.panes[self.active].tab().cwd.clone();
        let (rows, cols) = Self::embedded_size();
        match fuzzy::grep_files(&cwd, pattern, rows, cols, self.show_hidden) {
            Ok(picker) => {
                self.picker = Some(picker);
                self.clear_message();
            }
            Err(e) => self.msg(format!("grep: {e}"), MsgKind::Error),
        }
    }

    /// Apply the selection from a finished fzf picker.
    fn finish_picker(&mut self) {
        let Some(picker) = self.picker.take() else {
            return;
        };
        let Some(selection) = picker.selection() else {
            self.clear_message();
            self.refresh_all();
            return;
        };
        match picker.kind {
            fuzzy::Kind::Find => {
                let path = if let Some(relative) = selection.strip_suffix('/') {
                    picker.cwd.join(relative)
                } else {
                    picker.cwd.join(&selection)
                };
                if path.is_dir() {
                    self.panes[self.active].tab_mut().set_cwd(path.clone());
                    self.msg(format!("{}", path.display()), MsgKind::Info);
                } else if path.is_file() {
                    self.pending_external = Some(ExternalAction::System { path });
                } else {
                    self.msg(format!("Not found: {selection}"), MsgKind::Error);
                }
            }
            fuzzy::Kind::Grep => {
                let mut parts = selection.splitn(3, ':');
                let file = parts.next().unwrap_or("").trim().to_string();
                let line = parts.next().unwrap_or("").trim().to_string();
                if file.is_empty() || line.parse::<usize>().is_err() {
                    self.msg(format!("Cannot parse match: {selection}"), MsgKind::Error);
                    return;
                }
                let path = PathBuf::from(&file);
                let program = format!("{} +{}", editor_command(), line);
                self.pending_external = Some(ExternalAction::Edit {
                    path,
                    program: Some(program),
                });
            }
        }
        self.refresh_all();
    }

    /// Extract the archive under the cursor into a new directory in the pane.
    fn extract_current(&mut self) {
        let tab = self.panes[self.active].tab();
        let Some(archive) = tab.current_path() else {
            self.msg("No entry under cursor", MsgKind::Error);
            return;
        };
        if !ops::is_archive(&archive) {
            self.msg(
                "Not a supported archive (zip, tar, tgz, ...)",
                MsgKind::Error,
            );
            return;
        }
        let cwd = tab.cwd.clone();
        let dest = ops::unique_extract_dir(&ops::archive_stem(&archive), &cwd);
        match ops::extract_archive(&archive, &dest) {
            Ok(()) => {
                self.refresh_all();
                self.msg(format!("Extracted to {}", dest.display()), MsgKind::Success);
            }
            Err(e) => self.msg(format!("extract failed: {e}"), MsgKind::Error),
        }
    }

    fn begin_command(&mut self, prefix: &str) {
        self.input = prefix.chars().collect();
        self.input_pos = self.input.len();
        self.cmd_idx = self.cmd_history.len();
        self.mode = Mode::Command;
    }

    fn history_move(&mut self, dir: isize) {
        if self.cmd_history.is_empty() {
            return;
        }
        let new_idx = (self.cmd_idx as isize + dir).clamp(0, self.cmd_history.len() as isize) as usize;
        self.cmd_idx = new_idx;
        if new_idx < self.cmd_history.len() {
            self.input = self.cmd_history[new_idx].chars().collect();
        } else {
            self.input.clear();
        }
        self.input_pos = self.input.len();
    }

    fn save_settings(&self) {
        let text = format!(
            "# neofm settings\ntheme={}\nshow_hidden={}\nsort={}\nsort_reverse={}\n",
            self.theme.name.label(),
            self.show_hidden,
            self.sort.key.label(),
            self.sort.reverse,
        );
        let _ = std::fs::write(&self.config_path, text);
    }

    fn msg(&mut self, text: impl Into<String>, kind: MsgKind) {
        self.message = Some((text.into(), kind));
    }

    fn clear_message(&mut self) {
        self.message = None;
    }

    fn refresh_all(&mut self) {
        for pane in &mut self.panes {
            for tab in &mut pane.tabs {
                tab.reload();
            }
        }
        self.git_checked_at = None;
    }

    // ------------------------------------------------------------------
    // Ex commands
    // ------------------------------------------------------------------

    fn execute_command(&mut self, raw: &str) {
        let raw = raw.trim();
        if raw.is_empty() {
            return;
        }
        self.cmd_history.push(raw.to_string());
        self.cmd_idx = self.cmd_history.len();

        let mut parts = raw.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or("").trim_start_matches(':');
        let arg = parts.next().unwrap_or("").trim();
        let cwd = self.panes[self.active].tab().cwd.clone();
        let current_path = self.panes[self.active].tab().current_path();

        match cmd {
            "q" | "quit" | "qa" | "qall" => {
                self.should_quit = true;
                return;
            }
            "cd" => {
                let target = if arg.is_empty() {
                    self.home.clone()
                } else {
                    self.expand_path(arg, &cwd)
                };
                let target = std::fs::canonicalize(&target).unwrap_or(target);
                if target.is_dir() {
                    self.panes[self.active].tab_mut().set_cwd(target.clone());
                    self.msg(format!("{}", target.display()), MsgKind::Info);
                } else {
                    self.msg("Not a directory", MsgKind::Error);
                }
            }
            "mkdir" if !arg.is_empty() => {
                let path = self.expand_path(arg, &cwd);
                match ops::create_path(&path, true, &mut self.undo_stack) {
                    Ok(()) => {
                        self.refresh_all();
                        self.msg(format!("Created directory {}", path.display()), MsgKind::Success);
                    }
                    Err(e) => self.msg(format!("mkdir failed: {e}"), MsgKind::Error),
                }
            }
            "touch" | "new" if !arg.is_empty() => {
                let path = self.expand_path(arg, &cwd);
                match ops::create_path(&path, false, &mut self.undo_stack) {
                    Ok(()) => {
                        self.refresh_all();
                        self.msg(format!("Created {}", path.display()), MsgKind::Success);
                    }
                    Err(e) => self.msg(format!("touch failed: {e}"), MsgKind::Error),
                }
            }
            "rename" | "ren" if !arg.is_empty() => {
                let Some(from) = current_path else {
                    self.msg("No entry under cursor", MsgKind::Error);
                    return;
                };
                let to = self.expand_path(arg, &from.parent().unwrap_or(&cwd).to_path_buf());
                match ops::rename_path(&from, &to, &mut self.undo_stack) {
                    Ok(()) => {
                        self.refresh_all();
                        self.msg(format!("Renamed to {}", to.display()), MsgKind::Success);
                    }
                    Err(e) => self.msg(format!("Rename failed: {e}"), MsgKind::Error),
                }
            }
            "delete" | "del" | "d" => {
                let paths = self.panes[self.active].tab().selected_or_current();
                if paths.is_empty() {
                    self.msg("Nothing to delete", MsgKind::Error);
                    return;
                }
                self.confirm_paths = paths;
                self.confirm = Some((
                    format!("Delete {} item(s) to trash? [y/N]", self.confirm_paths.len()),
                    ConfirmKind::Delete,
                ));
                self.mode = Mode::Confirm;
            }
            "sort" if !arg.is_empty() => {
                if let Some(key) = SortKey::from_char(arg.chars().next().unwrap()) {
                    self.sort.key = key;
                    self.apply_sort();
                } else {
                    self.msg("Usage: :sort name|size|date|type", MsgKind::Error);
                }
            }
            "reverse" | "rev" => {
                self.sort.reverse = !self.sort.reverse;
                self.apply_sort();
            }
            "hidden" => self.toggle_hidden(),
            "theme" => {
                if arg.is_empty() {
                    self.cycle_theme();
                } else if let Some(name) = ThemeName::parse(arg) {
                    self.set_theme(name);
                } else {
                    self.msg("Unknown theme", MsgKind::Error);
                }
            }
            "yankpath" | "yp" => self.yank_path(),
            "themes" => {
                let list: Vec<&str> = ThemeName::ALL.iter().map(|t| t.label()).collect();
                self.msg(format!("Themes: {}", list.join(", ")), MsgKind::Info);
            }
            "filter" => {
                self.panes[self.active].tab_mut().set_filter(arg.to_string());
                if arg.is_empty() {
                    self.msg("Filter cleared", MsgKind::Info);
                } else {
                    self.msg(format!("Filter: {arg}"), MsgKind::Info);
                }
            }
            "tabnew" => {
                let target = self.expand_path(arg, &cwd);
                self.panes[self.active].new_tab(target, self.sort, self.show_hidden);
                self.msg("New tab opened", MsgKind::Info);
            }
            "tabclose" => {
                self.panes[self.active].close_tab(self.sort, self.show_hidden);
                self.msg("Tab closed", MsgKind::Info);
            }
            "mark" if !arg.is_empty() => {
                let mut chars = arg.chars();
                let c = chars.next().unwrap();
                let rest: String = chars.collect();
                let path = if rest.trim().is_empty() {
                    current_path
                } else {
                    Some(self.expand_path(rest.trim(), &cwd))
                };
                if let Some(path) = path {
                    self.marks.insert(c, path.clone());
                    self.msg(format!("Mark '{c} -> {}", path.display()), MsgKind::Success);
                }
            }
            "marks" | "bookmarks" => {
                if self.marks.is_empty() {
                    self.msg("No marks set", MsgKind::Info);
                } else {
                    let mut list: Vec<String> = self
                        .marks
                        .iter()
                        .map(|(c, p)| format!("'{c} {}", p.display()))
                        .collect();
                    list.sort();
                    self.msg(format!("Marks: {}", list.join("  ")), MsgKind::Info);
                }
            }
            "help" | "h" => self.open_help(),
            "lg" | "lazygit" => self.open_lazygit(),
            "extract" | "x" => self.extract_current(),
            "fzf" | "find" => self.open_fuzzy_find(),
            "grep" => self.open_grep(arg),
            "open" => {
                if arg.is_empty() {
                    self.open_current();
                } else {
                    let Some(path) = current_path.clone() else {
                        self.msg("No entry under cursor", MsgKind::Error);
                        return;
                    };
                    self.pending_external = Some(ExternalAction::Run {
                        path,
                        program: arg.to_string(),
                    });
                }
            }
            "view" => {
                let Some(path) = current_path.clone() else {
                    self.msg("No entry under cursor", MsgKind::Error);
                    return;
                };
                self.pending_external = Some(ExternalAction::View {
                    path,
                    program: if arg.is_empty() { None } else { Some(arg.to_string()) },
                });
            }
            "edit" => {
                let Some(path) = current_path.clone() else {
                    self.msg("No entry under cursor", MsgKind::Error);
                    return;
                };
                self.pending_external = Some(ExternalAction::Edit {
                    path,
                    program: if arg.is_empty() { None } else { Some(arg.to_string()) },
                });
            }
            "run" if !arg.is_empty() => {
                let path = self.run_target.take().or_else(|| current_path.clone());
                let Some(path) = path else {
                    self.msg("No entry under cursor", MsgKind::Error);
                    return;
                };
                self.pending_external = Some(ExternalAction::Run {
                    path,
                    program: arg.to_string(),
                });
            }
            "pwd" => self.msg(format!("{}", cwd.display()), MsgKind::Info),
            "clear" => {
                self.panes[self.active].tab_mut().clear_select();
                self.search_query.clear();
                self.msg("Selection cleared", MsgKind::Info);
            }
            "undo" | "u" => self.do_undo(),
            "redo" => self.do_redo(),
            "trash" => self.msg(format!("Trash: {}", self.trash_dir.display()), MsgKind::Info),
            _ => self.msg(format!("E492: Not an editor command: {cmd}"), MsgKind::Error),
        }
    }

    fn expand_path(&self, arg: &str, cwd: &Path) -> PathBuf {
        if arg.is_empty() || arg == "." {
            return cwd.to_path_buf();
        }
        if arg == "~" || arg.starts_with("~/") {
            let rest = arg.strip_prefix('~').unwrap_or(arg).trim_start_matches('/');
            return self.home.join(rest);
        }
        let path = Path::new(arg);
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            cwd.join(path)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("neofm-{tag}-{nanos}"));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn cut_and_paste_refreshes_source_pane() {
        let root = temp_root("cross-pane");
        let left = root.join("left");
        let right = root.join("right");
        std::fs::create_dir(&left).unwrap();
        std::fs::create_dir(&right).unwrap();
        let file = left.join("note.txt");
        std::fs::write(&file, "hello").unwrap();

        let mut app = App::new().unwrap();
        app.panes[0].tab_mut().set_cwd(left.clone());
        app.panes[1].tab_mut().set_cwd(right.clone());
        app.active = 1; // paste on the right, like the reported scenario
        app.clipboard = Clipboard {
            paths: vec![file.clone()],
            cut: true,
        };

        app.paste(false);

        assert!(!file.exists(), "file should be gone from the source dir");
        assert!(right.join("note.txt").exists(), "file should be in the target dir");
        assert!(
            app.panes[0]
                .tab()
                .entries
                .iter()
                .all(|e| e.name != "note.txt"),
            "source pane must be refreshed after a cross-pane cut/paste"
        );
        assert!(
            app.panes[1].tab().entries.iter().any(|e| e.name == "note.txt"),
            "target pane must show the pasted file"
        );

        std::fs::remove_dir_all(root).unwrap();
    }
}
