use ratatui::style::{Color, Modifier, Style};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeName {
    Nvim,
    Nord,
    Dracula,
    Gruvbox,
    Solarized,
}

impl ThemeName {
    pub const ALL: [ThemeName; 5] = [
        ThemeName::Nvim,
        ThemeName::Nord,
        ThemeName::Dracula,
        ThemeName::Gruvbox,
        ThemeName::Solarized,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ThemeName::Nvim => "nvim",
            ThemeName::Nord => "nord",
            ThemeName::Dracula => "dracula",
            ThemeName::Gruvbox => "gruvbox",
            ThemeName::Solarized => "solarized",
        }
    }

    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|t| *t == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|t| t.label().eq_ignore_ascii_case(s))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub name: ThemeName,
    pub fg: Color,
    pub bg: Color,
    pub border: Color,
    pub border_active: Color,
    pub cursor_bg: Color,
    pub cursor_fg: Color,
    pub selected_bg: Color,
    pub selected_fg: Color,
    pub dir: Color,
    pub file: Color,
    pub exe: Color,
    pub link: Color,
    pub hidden: Color,
    pub status_bg: Color,
    pub status_fg: Color,
    pub cmd_bg: Color,
    pub cmd_fg: Color,
    pub search: Color,
    pub error: Color,
    pub success: Color,
    pub tab_active: Color,
    pub tab_inactive: Color,
    pub popup_bg: Color,
}

impl Default for Theme {
    fn default() -> Self {
        Self::get(ThemeName::Nvim)
    }
}

impl Theme {
    pub fn get(name: ThemeName) -> Self {
        match name {
            ThemeName::Nvim => Self {
                name,
                fg: Color::Gray,
                bg: Color::Reset,
                border: Color::DarkGray,
                border_active: Color::LightGreen,
                cursor_bg: Color::LightYellow,
                cursor_fg: Color::Black,
                selected_bg: Color::Rgb(0, 0, 139),
                selected_fg: Color::White,
                dir: Color::Cyan,
                file: Color::Gray,
                exe: Color::LightGreen,
                link: Color::LightMagenta,
                hidden: Color::DarkGray,
                status_bg: Color::DarkGray,
                status_fg: Color::White,
                cmd_bg: Color::Reset,
                cmd_fg: Color::LightYellow,
                search: Color::LightYellow,
                error: Color::LightRed,
                success: Color::LightGreen,
                tab_active: Color::LightGreen,
                tab_inactive: Color::DarkGray,
                popup_bg: Color::Black,
            },
            ThemeName::Nord => Self {
                name,
                fg: Color::Rgb(216, 222, 233),
                bg: Color::Rgb(46, 52, 64),
                border: Color::Rgb(76, 86, 106),
                border_active: Color::Rgb(143, 188, 187),
                cursor_bg: Color::Rgb(143, 188, 187),
                cursor_fg: Color::Rgb(46, 52, 64),
                selected_bg: Color::Rgb(76, 86, 106),
                selected_fg: Color::Rgb(216, 222, 233),
                dir: Color::Rgb(129, 161, 193),
                file: Color::Rgb(216, 222, 233),
                exe: Color::Rgb(163, 190, 140),
                link: Color::Rgb(180, 142, 173),
                hidden: Color::Rgb(76, 86, 106),
                status_bg: Color::Rgb(59, 66, 82),
                status_fg: Color::Rgb(216, 222, 233),
                cmd_bg: Color::Rgb(46, 52, 64),
                cmd_fg: Color::Rgb(235, 203, 139),
                search: Color::Rgb(235, 203, 139),
                error: Color::Rgb(191, 97, 106),
                success: Color::Rgb(163, 190, 140),
                tab_active: Color::Rgb(143, 188, 187),
                tab_inactive: Color::Rgb(76, 86, 106),
                popup_bg: Color::Rgb(46, 52, 64),
            },
            ThemeName::Dracula => Self {
                name,
                fg: Color::Rgb(248, 248, 242),
                bg: Color::Rgb(40, 42, 54),
                border: Color::Rgb(68, 71, 90),
                border_active: Color::Rgb(189, 147, 249),
                cursor_bg: Color::Rgb(189, 147, 249),
                cursor_fg: Color::Rgb(40, 42, 54),
                selected_bg: Color::Rgb(68, 71, 90),
                selected_fg: Color::Rgb(248, 248, 242),
                dir: Color::Rgb(139, 233, 253),
                file: Color::Rgb(248, 248, 242),
                exe: Color::Rgb(80, 250, 123),
                link: Color::Rgb(255, 121, 198),
                hidden: Color::Rgb(98, 114, 164),
                status_bg: Color::Rgb(68, 71, 90),
                status_fg: Color::Rgb(248, 248, 242),
                cmd_bg: Color::Rgb(40, 42, 54),
                cmd_fg: Color::Rgb(241, 250, 140),
                search: Color::Rgb(241, 250, 140),
                error: Color::Rgb(255, 85, 85),
                success: Color::Rgb(80, 250, 123),
                tab_active: Color::Rgb(189, 147, 249),
                tab_inactive: Color::Rgb(98, 114, 164),
                popup_bg: Color::Rgb(40, 42, 54),
            },
            ThemeName::Gruvbox => Self {
                name,
                fg: Color::Rgb(235, 219, 178),
                bg: Color::Rgb(40, 40, 40),
                border: Color::Rgb(88, 88, 88),
                border_active: Color::Rgb(184, 187, 38),
                cursor_bg: Color::Rgb(184, 187, 38),
                cursor_fg: Color::Rgb(40, 40, 40),
                selected_bg: Color::Rgb(88, 88, 88),
                selected_fg: Color::Rgb(235, 219, 178),
                dir: Color::Rgb(131, 165, 152),
                file: Color::Rgb(235, 219, 178),
                exe: Color::Rgb(184, 187, 38),
                link: Color::Rgb(211, 134, 155),
                hidden: Color::Rgb(124, 111, 100),
                status_bg: Color::Rgb(60, 56, 54),
                status_fg: Color::Rgb(235, 219, 178),
                cmd_bg: Color::Rgb(40, 40, 40),
                cmd_fg: Color::Rgb(250, 189, 47),
                search: Color::Rgb(250, 189, 47),
                error: Color::Rgb(204, 36, 29),
                success: Color::Rgb(184, 187, 38),
                tab_active: Color::Rgb(184, 187, 38),
                tab_inactive: Color::Rgb(124, 111, 100),
                popup_bg: Color::Rgb(40, 40, 40),
            },
            ThemeName::Solarized => Self {
                name,
                fg: Color::Rgb(133, 153, 0),
                bg: Color::Rgb(0, 43, 54),
                border: Color::Rgb(88, 110, 117),
                border_active: Color::Rgb(181, 137, 0),
                cursor_bg: Color::Rgb(181, 137, 0),
                cursor_fg: Color::Rgb(0, 43, 54),
                selected_bg: Color::Rgb(7, 54, 66),
                selected_fg: Color::Rgb(133, 153, 0),
                dir: Color::Rgb(38, 139, 210),
                file: Color::Rgb(133, 153, 0),
                exe: Color::Rgb(42, 161, 152),
                link: Color::Rgb(211, 54, 130),
                hidden: Color::Rgb(88, 110, 117),
                status_bg: Color::Rgb(7, 54, 66),
                status_fg: Color::Rgb(133, 153, 0),
                cmd_bg: Color::Rgb(0, 43, 54),
                cmd_fg: Color::Rgb(181, 137, 0),
                search: Color::Rgb(181, 137, 0),
                error: Color::Rgb(220, 50, 47),
                success: Color::Rgb(42, 161, 152),
                tab_active: Color::Rgb(181, 137, 0),
                tab_inactive: Color::Rgb(88, 110, 117),
                popup_bg: Color::Rgb(0, 43, 54),
            },
        }
    }

    pub fn base(&self) -> Style {
        Style::default().fg(self.fg).bg(self.bg)
    }

    pub fn cursor(&self) -> Style {
        Style::default()
            .fg(self.cursor_fg)
            .bg(self.cursor_bg)
            .add_modifier(Modifier::BOLD)
    }

    pub fn selected(&self) -> Style {
        Style::default().fg(self.selected_fg).bg(self.selected_bg)
    }

    pub fn error(&self) -> Style {
        Style::default().fg(self.error).add_modifier(Modifier::BOLD)
    }

    pub fn success(&self) -> Style {
        Style::default().fg(self.success).add_modifier(Modifier::BOLD)
    }
}
