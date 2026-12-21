use crate::app::{App, Mode, MsgKind};
use crate::fs::FileEntry;
use crate::pane::Pane;
use crate::theme::Theme;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

pub fn draw(f: &mut Frame, app: &mut App) {
    if let Some(session) = &app.lazygit {
        let area = crate::embed::embedded_area(f.area().width, f.area().height);
        session.draw(f, area);
        return;
    }
    if let Some(picker) = &app.picker {
        let area = crate::embed::embedded_area(f.area().width, f.area().height);
        picker.session.draw(f, area);
        return;
    }
    let theme = app.theme;
    let search = app.search_query.clone();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(6),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(f.area());

    let pane_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(chunks[0]);

    app.panes_rects = [pane_chunks[0], pane_chunks[1]];
    draw_pane(f, app, 0, pane_chunks[0], theme, &search);
    draw_pane(f, app, 1, pane_chunks[1], theme, &search);
    draw_status(f, app, chunks[1], theme);
    draw_cmdline(f, app, chunks[2], theme);

    if app.sort_menu {
        draw_sort_menu(f, app, theme);
    }
    if let Some(menu) = &app.open_menu {
        draw_open_menu(f, app, menu, theme);
    }
    if let Some((msg, _)) = &app.confirm {
        draw_confirm(f, msg, theme);
    }
    if app.show_help {
        draw_help(f, theme);
    }
}

fn draw_pane(f: &mut Frame, app: &mut App, idx: usize, area: Rect, theme: Theme, search: &str) {
    let active = idx == app.active;
    let pane = &mut app.panes[idx];
    let title = tab_title(pane, theme);
    let border_style = if active {
        Style::default().fg(theme.border_active)
    } else {
        Style::default().fg(theme.border)
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style)
        .title(title);
    let inner = block.inner(area);
    f.render_widget(block, area);

    let header_area = Rect {
        x: inner.x,
        y: inner.y,
        width: inner.width,
        height: 1,
    };
    let list_area = Rect {
        x: inner.x,
        y: inner.y + 1,
        width: inner.width,
        height: inner.height.saturating_sub(1),
    };
    pane.view_height = list_area.height as usize;
    let view_height = pane.view_height;
    let scroll = {
        let tab = pane.tab_mut();
        tab.clamp_scroll(view_height);
        tab.scroll
    };
    let tab = pane.tab();
    let name_w = (list_area.width as usize).saturating_sub(23).max(8);

    let header_style = Style::default()
        .fg(theme.border_active)
        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
    let header = Line::from(vec![
        Span::styled(pad_right(" Name", name_w), header_style),
        Span::styled(format!("{:>9}", "Size"), header_style),
        Span::styled(format!("{:>11}", "Modified"), header_style),
    ]);
    f.render_widget(Paragraph::new(header), header_area);

    let start = scroll;
    let end = (start + pane.view_height).min(tab.entries.len());
    let mut lines = Vec::with_capacity(end.saturating_sub(start));

    for i in start..end {
        let entry = &tab.entries[i];
        let is_cursor = active && i == tab.cursor;
        let is_selected = tab.selected.contains(&entry.path);
        let mut row_style = theme.base();
        if is_selected {
            row_style = theme.selected();
        }
        if is_cursor {
            row_style = theme.cursor();
        }

        let mut name_style = if is_cursor {
            theme.cursor()
        } else if is_selected {
            theme.selected()
        } else {
            entry_style(entry, theme)
        };
        let is_match = !search.is_empty()
            && entry.name.to_lowercase().contains(&search.to_lowercase());
        if is_match {
            if is_cursor {
                // Keep the cursor's readable fg/bg; only add an underline.
                name_style = name_style.add_modifier(Modifier::UNDERLINED);
            } else {
                name_style = name_style.patch(
                    Style::default()
                        .fg(theme.search)
                        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                );
            }
        }

        let glyph = if entry.is_dir {
            "▸"
        } else if entry.is_symlink {
            "→"
        } else if entry.is_executable {
            "◆"
        } else {
            "·"
        };
        let name = truncate(&format!("{glyph} {}", entry.name), name_w);
        let line = Line::from(vec![
            Span::styled(pad_right(&name, name_w), name_style),
            Span::styled(format!("{:>9}", entry.size_string()), row_style),
            Span::styled(format!("{:>11}", entry.modified_string()), row_style),
        ])
        .style(row_style);
        lines.push(line);
    }

    if lines.is_empty() {
        let text = if tab.filter.is_empty() {
            "  (empty directory)"
        } else {
            "  (no matching entries)"
        };
        lines.push(Line::from(Span::styled(text, Style::default().fg(theme.border))));
    }

    f.render_widget(Paragraph::new(lines), list_area);
}

fn entry_style(entry: &FileEntry, theme: Theme) -> Style {
    if entry.is_hidden {
        Style::default().fg(theme.hidden)
    } else if entry.is_dir {
        Style::default().fg(theme.dir).add_modifier(Modifier::BOLD)
    } else if entry.is_executable {
        Style::default().fg(theme.exe)
    } else if entry.is_symlink {
        Style::default().fg(theme.link)
    } else {
        Style::default().fg(theme.file)
    }
}

fn tab_title(pane: &Pane, theme: Theme) -> Line<'static> {
    let mut spans = vec![Span::raw(" ")];
    for (i, tab) in pane.tabs.iter().enumerate() {
        let name = tab
            .cwd
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("/");
        let label = format!(" {}:{} ", i + 1, truncate(name, 18));
        let style = if i == pane.active {
            Style::default()
                .fg(theme.cursor_fg)
                .bg(theme.tab_active)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.tab_inactive)
        };
        spans.push(Span::styled(label, style));
    }
    spans.push(Span::raw(" "));
    Line::from(spans)
}

fn draw_status(f: &mut Frame, app: &App, area: Rect, theme: Theme) {
    let mode = match app.mode {
        Mode::Normal if app.pending.op.is_some() => "OPERATOR",
        Mode::Normal if app.pending.g || app.pending.mark || app.pending.mark_jump => "PENDING",
        Mode::Normal => "NORMAL",
        Mode::Visual => "VISUAL",
        Mode::Command => "COMMAND",
        Mode::Search => "SEARCH",
        Mode::Confirm => "CONFIRM",
        Mode::Help => "HELP",
        Mode::SortMenu => "SORT",
        Mode::OpenWith => "OPEN WITH",
    };
    let tab = app.panes[app.active].tab();
    let selected = tab.selected.len();
    let cwd = tab.cwd.to_string_lossy();
    let sep = Span::raw(" │ ");

    let mut spans = vec![
        Span::styled(
            format!("  P{} {mode}  ", app.panes[app.active].id + 1),
            Style::default()
                .fg(theme.cursor_fg)
                .bg(theme.tab_active)
                .add_modifier(Modifier::BOLD),
        ),
        sep.clone(),
        Span::styled(truncate(&cwd, 40), Style::default().fg(theme.fg)),
        sep.clone(),
        Span::styled(
            format!("{} items", tab.entries.len().saturating_sub(1)),
            Style::default().fg(theme.border),
        ),
        sep.clone(),
        Span::styled(
            format!("{selected} selected"),
            Style::default().fg(theme.selected_fg),
        ),
        sep.clone(),
        Span::styled(
            format!("sort:{} {}", tab.sort.key.label(), if tab.sort.reverse { "↓" } else { "↑" }),
            Style::default().fg(theme.border),
        ),
        sep.clone(),
        Span::styled(
            format!("hidden:{}", if app.show_hidden { "on" } else { "off" }),
            Style::default().fg(theme.border),
        ),
        sep.clone(),
        Span::styled(
            format!("theme:{}", theme.name.label()),
            Style::default().fg(theme.border),
        ),
    ];
    if !app.search_query.is_empty() {
        spans.push(sep);
        spans.push(Span::styled(
            format!("/{}", app.search_query),
            Style::default().fg(theme.search),
        ));
    }
    f.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(theme.status_bg).fg(theme.status_fg)),
        area,
    );
}

fn draw_cmdline(f: &mut Frame, app: &App, area: Rect, theme: Theme) {
    match app.mode {
        Mode::Command | Mode::Search => {
            let prefix = if app.mode == Mode::Command { ":" } else { "/" };
            let mut spans = vec![Span::styled(
                prefix,
                Style::default()
                    .fg(theme.cmd_fg)
                    .add_modifier(Modifier::BOLD),
            )];
            for (i, c) in app.input.iter().enumerate() {
                let style = if i == app.input_pos {
                    Style::default().fg(theme.cmd_bg).bg(theme.cmd_fg)
                } else {
                    Style::default().fg(theme.cmd_fg)
                };
                spans.push(Span::styled(c.to_string(), style));
            }
            if app.input_pos >= app.input.len() {
                spans.push(Span::styled(
                    " ",
                    Style::default().fg(theme.cmd_bg).bg(theme.cmd_fg),
                ));
            }
            f.render_widget(
                Paragraph::new(Line::from(spans)).style(Style::default().bg(theme.cmd_bg)),
                area,
            );
        }
        _ => {
            let (text, style) = match &app.message {
                Some((msg, kind)) => (
                    format!(" {msg}"),
                    match kind {
                        MsgKind::Info => Style::default().fg(theme.fg),
                        MsgKind::Error => theme.error(),
                        MsgKind::Success => theme.success(),
                    },
                ),
                None => (
                    " K help  │  o open with  │  : commands  │  / search  │  <Tab> switch pane".to_string(),
                    Style::default().fg(theme.border),
                ),
            };
            f.render_widget(
                Paragraph::new(Line::from(Span::styled(text, style))).style(theme.base()),
                area,
            );
        }
    }
}

fn draw_confirm(f: &mut Frame, msg: &str, theme: Theme) {
    let area = centered_rect(50, 20, f.area());
    f.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.error))
        .style(Style::default().bg(theme.popup_bg))
        .title(" Confirm ");
    let inner = block.inner(area);
    f.render_widget(block, area);
    let lines = vec![
        Line::from(Span::styled(msg, Style::default().fg(theme.fg))),
        Line::from(Span::raw("")),
        Line::from(Span::styled(
            "  y / Enter  confirm     n / Esc  cancel",
            Style::default().fg(theme.border),
        )),
    ];
    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_sort_menu(f: &mut Frame, app: &App, theme: Theme) {
    let area = centered_rect(30, 40, f.area());
    f.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.border_active))
        .style(Style::default().bg(theme.popup_bg))
        .title(" Sort by ");
    let inner = block.inner(area);
    f.render_widget(block, area);

    let keys = [
        ('n', "name"),
        ('s', "size"),
        ('d', "date"),
        ('t', "type"),
        ('r', "reverse order"),
    ];
    let lines: Vec<Line> = keys
        .iter()
        .map(|(key, label)| {
            let current = match key {
                'r' => app.sort.reverse,
                _ => crate::pane::SortKey::from_char(*key) == Some(app.sort.key),
            };
            let marker = if current { "▸" } else { " " };
            let style = if current {
                Style::default().fg(theme.cursor_bg).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.fg)
            };
            Line::from(Span::styled(
                format!("  {marker} {key}  {label}"),
                style,
            ))
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_open_menu(f: &mut Frame, app: &App, menu: &crate::app::OpenMenu, theme: Theme) {
    let area = centered_rect(64, 55, f.area());
    f.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.border_active))
        .style(Style::default().bg(theme.popup_bg))
        .title(format!(" Open {} with… ", truncate(&menu.filename, 30)));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let width = inner.width as usize;
    let mut lines: Vec<Line> = menu
        .options
        .iter()
        .enumerate()
        .map(|(i, option)| {
            let style = if i == app.open_selected {
                theme.cursor()
            } else {
                Style::default().fg(theme.fg)
            };
            let text = format!("  {}  {:<22} {}", option.key, option.label, option.detail);
            Line::from(Span::styled(pad_right(&truncate(&text, width), width), style))
        })
        .collect();
    lines.push(Line::from(Span::raw("")));
    lines.push(Line::from(Span::styled(
        "  j/k or 1-4 select   Enter confirm   Esc cancel",
        Style::default().fg(theme.border),
    )));
    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_help(f: &mut Frame, theme: Theme) {
    let area = centered_rect(84, 90, f.area());
    f.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.border_active))
        .style(Style::default().bg(theme.popup_bg))
        .title(" neofm help — press any key to close ");
    let inner = block.inner(area);
    f.render_widget(block, area);

    let heading = Style::default()
        .fg(theme.dir)
        .add_modifier(Modifier::BOLD);
    let rows: Vec<(&str, &str)> = vec![
        ("-- MOTIONS", ""),
        ("h / -", "parent directory"),
        ("j / k", "down / up (count prefix works: 5j)"),
        ("l / Enter", "enter directory / open file with system default"),
        ("o", "choose how to open a file (bat, editor, system, custom)"),
        ("gg / G", "first / last entry"),
        ("0 / $", "first / last entry"),
        ("<C-d> / <C-u>", "half page down / up"),
        ("<C-f> / <C-b>", "full page down / up"),
        ("<C-o> / <C-i>", "jumplist back / forward"),
        ("-- OPERATORS", ""),
        ("dj / yj / cj", "delete / yank / cut range"),
        ("dd / yy / cc", "delete / yank / cut entry under cursor"),
        ("Y / yP", "copy path(s) to system clipboard"),
        ("dgg / yG", "operate from cursor to top / bottom"),
        ("v ... d|y|c", "visual select with motions, then operate"),
        ("V", "select all"),
        ("p / P", "paste here / paste into parent"),
        ("u / <C-r>", "undo / redo"),
        ("-- SEARCH & MARK", ""),
        ("/ / ?", "search forward / backward"),
        ("n / N", "next / previous match"),
        ("m{a-z}", "set bookmark at current entry"),
        ("'a / `a", "jump to bookmark"),
        ("-- TABS & PANES", ""),
        ("<Tab>", "switch pane"),
        ("<C-w>h / <C-w>l", "focus left / right pane"),
        ("gt / gT", "next / previous tab"),
        (":tabnew / :tabclose", "new / close tab"),
        (":view / :edit / :run", "open file with bat / editor / custom command"),
        ("-- OTHER", ""),
        ("s", "sort menu"),
        (".", "toggle hidden files"),
        ("T", "cycle theme"),
        ("a / A", "create file / directory"),
        ("R", "rename"),
        ("x", "extract archive into a new folder"),
        ("f", "fuzzy find files (fzf) in this directory tree"),
        ("F / :grep text", "grep file contents (rg + fzf)"),
        (":filter text", "filter entries"),
        ("gl / :lg / <C-g>", "lazygit inside neofm (80% of screen)"),
        ("q / :q", "quit"),
        ("K / :help", "this help"),
    ];

    let mut lines = Vec::new();
    let mut left: Vec<Line> = Vec::new();
    for (key, desc) in rows {
        if key.starts_with("--") {
            lines.extend(left.drain(..));
            lines.push(Line::from(Span::styled(key.to_string(), heading)));
            continue;
        }
        left.push(Line::from(vec![
            Span::styled(format!("  {key:<18}", ), Style::default().fg(theme.exe)),
            Span::styled(desc.to_string(), Style::default().fg(theme.fg)),
        ]));
    }
    lines.extend(left);
    f.render_widget(Paragraph::new(lines), inner);
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);
    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1]);
    horizontal[1]
}

fn truncate(s: &str, width: usize) -> String {
    if s.width() <= width {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let w = c.to_string().width();
        if used + w > width.saturating_sub(1) {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push('…');
    out
}

fn pad_right(s: &str, width: usize) -> String {
    let w = s.width();
    if w >= width {
        return s.to_string();
    }
    format!("{s}{}", " ".repeat(width - w))
}
