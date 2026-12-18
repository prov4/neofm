use crate::fs::{read_entries, FileEntry};
use std::cmp::Ordering;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Size,
    Modified,
    Type,
}

impl SortKey {
    pub fn label(self) -> &'static str {
        match self {
            SortKey::Name => "name",
            SortKey::Size => "size",
            SortKey::Modified => "date",
            SortKey::Type => "type",
        }
    }

    pub fn from_char(c: char) -> Option<Self> {
        match c.to_ascii_lowercase() {
            'n' => Some(SortKey::Name),
            's' => Some(SortKey::Size),
            'd' | 'm' => Some(SortKey::Modified),
            't' | 'e' => Some(SortKey::Type),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Sort {
    pub key: SortKey,
    pub reverse: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Self {
            key: SortKey::Name,
            reverse: false,
        }
    }
}

pub fn sort_entries(entries: &mut [FileEntry], sort: Sort) {
    entries.sort_by(|a, b| {
        if a.is_parent() {
            return Ordering::Less;
        }
        if b.is_parent() {
            return Ordering::Greater;
        }
        let ord = match sort.key {
            SortKey::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            SortKey::Size => a.size.cmp(&b.size),
            SortKey::Modified => a.modified.cmp(&b.modified),
            SortKey::Type => a
                .ext()
                .to_lowercase()
                .cmp(&b.ext().to_lowercase())
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
        };
        if sort.reverse {
            ord.reverse()
        } else {
            ord
        }
    });
}

#[derive(Clone, Debug)]
pub struct Tab {
    pub cwd: PathBuf,
    pub entries: Vec<FileEntry>,
    pub cursor: usize,
    pub scroll: usize,
    pub selected: HashSet<PathBuf>,
    pub filter: String,
    pub sort: Sort,
    pub show_hidden: bool,
    pub history: Vec<PathBuf>,
    pub history_idx: usize,
}

impl Tab {
    pub fn new(cwd: PathBuf, sort: Sort, show_hidden: bool) -> Self {
        let mut tab = Self {
            cwd,
            entries: Vec::new(),
            cursor: 0,
            scroll: 0,
            selected: HashSet::new(),
            filter: String::new(),
            sort,
            show_hidden,
            history: Vec::new(),
            history_idx: 0,
        };
        tab.history.push(tab.cwd.clone());
        tab.load();
        tab
    }

    pub fn load(&mut self) {
        let mut loaded = read_entries(&self.cwd, self.show_hidden).unwrap_or_default();
        if !self.filter.is_empty() {
            let q = self.filter.to_lowercase();
            loaded.retain(|e| e.is_parent() || e.name.to_lowercase().contains(&q));
        }
        sort_entries(&mut loaded, self.sort);
        self.entries = loaded;
        self.clamp();
    }

    pub fn reload(&mut self) {
        self.load();
    }

    fn clamp(&mut self) {
        if self.entries.is_empty() {
            self.cursor = 0;
            self.scroll = 0;
        } else if self.cursor >= self.entries.len() {
            self.cursor = self.entries.len() - 1;
        }
        self.selected
            .retain(|p| self.entries.iter().any(|e| &e.path == p));
    }

    pub fn current(&self) -> Option<&FileEntry> {
        self.entries.get(self.cursor)
    }

    pub fn current_path(&self) -> Option<PathBuf> {
        self.current().map(|e| e.path.clone())
    }

    pub fn move_cursor(&mut self, delta: isize, height: usize) {
        if self.entries.is_empty() {
            return;
        }
        let last = self.entries.len() - 1;
        let next = (self.cursor as isize + delta).clamp(0, last as isize) as usize;
        self.cursor = next;
        self.clamp_scroll(height);
    }

    pub fn cursor_to(&mut self, idx: usize, height: usize) {
        if self.entries.is_empty() {
            return;
        }
        self.cursor = idx.min(self.entries.len() - 1);
        self.clamp_scroll(height);
    }

    pub fn clamp_scroll(&mut self, height: usize) {
        let h = height.max(1);
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        }
        if self.cursor >= self.scroll + h {
            self.scroll = self.cursor + 1 - h;
        }
    }

    pub fn toggle_select(&mut self) {
        if let Some(entry) = self.current() {
            if entry.is_parent() {
                return;
            }
            let path = entry.path.clone();
            if !self.selected.remove(&path) {
                self.selected.insert(path);
            }
        }
    }

    pub fn select_all(&mut self) {
        for entry in &self.entries {
            if !entry.is_parent() {
                self.selected.insert(entry.path.clone());
            }
        }
    }

    pub fn clear_select(&mut self) {
        self.selected.clear();
    }

    pub fn selected_or_current(&self) -> Vec<PathBuf> {
        if !self.selected.is_empty() {
            self.selected.iter().cloned().collect()
        } else {
            self.current()
                .filter(|e| !e.is_parent())
                .map(|e| vec![e.path.clone()])
                .unwrap_or_default()
        }
    }

    pub fn set_cwd(&mut self, path: PathBuf) {
        if path == self.cwd {
            return;
        }
        self.history.truncate(self.history_idx + 1);
        self.history.push(path.clone());
        self.history_idx = self.history.len() - 1;
        self.cwd = path;
        self.reset_view();
    }

    fn reset_view(&mut self) {
        self.cursor = 0;
        self.scroll = 0;
        self.selected.clear();
        self.filter.clear();
        self.load();
    }

    pub fn go_back(&mut self) -> bool {
        if self.history_idx > 0 {
            self.history_idx -= 1;
            self.cwd = self.history[self.history_idx].clone();
            self.reset_view();
            true
        } else {
            false
        }
    }

    pub fn go_forward(&mut self) -> bool {
        if self.history_idx + 1 < self.history.len() {
            self.history_idx += 1;
            self.cwd = self.history[self.history_idx].clone();
            self.reset_view();
            true
        } else {
            false
        }
    }

    pub fn parent(&self) -> Option<&Path> {
        self.cwd.parent()
    }

    pub fn set_sort(&mut self, sort: Sort) {
        self.sort = sort;
        self.load();
    }

    pub fn set_filter(&mut self, filter: String) {
        self.filter = filter;
        self.cursor = 0;
        self.scroll = 0;
        self.load();
    }

    /// Search from `from` inclusive in the given direction, wrapping around.
    pub fn find_match(&self, query: &str, from: usize, reverse: bool) -> Option<usize> {
        if query.is_empty() || self.entries.is_empty() {
            return None;
        }
        let q = query.to_lowercase();
        let len = self.entries.len();
        let start = from.min(len - 1);
        for step in 0..len {
            let i = if reverse {
                (start + len - step) % len
            } else {
                (start + step) % len
            };
            if !self.entries[i].is_parent()
                && self.entries[i].name.to_lowercase().contains(&q)
            {
                return Some(i);
            }
        }
        None
    }
}

#[derive(Clone, Debug)]
pub struct Pane {
    pub id: usize,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub view_height: usize,
}

impl Pane {
    pub fn new(id: usize, cwd: PathBuf, sort: Sort, show_hidden: bool) -> Self {
        Self {
            id,
            tabs: vec![Tab::new(cwd, sort, show_hidden)],
            active: 0,
            view_height: 20,
        }
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    pub fn new_tab(&mut self, cwd: PathBuf, sort: Sort, show_hidden: bool) {
        self.tabs.push(Tab::new(cwd, sort, show_hidden));
        self.active = self.tabs.len() - 1;
    }

    pub fn close_tab(&mut self, sort: Sort, show_hidden: bool) {
        if self.tabs.len() <= 1 {
            let cwd = self.tab().cwd.clone();
            self.tabs[0] = Tab::new(cwd, sort, show_hidden);
            return;
        }
        self.tabs.remove(self.active);
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
    }

    pub fn next_tab(&mut self) {
        if !self.tabs.is_empty() {
            self.active = (self.active + 1) % self.tabs.len();
        }
    }

    pub fn prev_tab(&mut self) {
        if !self.tabs.is_empty() {
            self.active = (self.active + self.tabs.len() - 1) % self.tabs.len();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    fn entry(name: &str, size: u64) -> FileEntry {
        FileEntry {
            name: name.to_string(),
            path: PathBuf::from("/tmp").join(name),
            is_dir: false,
            is_hidden: false,
            is_executable: false,
            is_symlink: false,
            size,
            modified: UNIX_EPOCH.into(),
        }
    }

    #[test]
    fn parent_stays_first_and_sort_reverses() {
        let mut entries = vec![
            entry("..", 0),
            entry("b.txt", 30),
            entry("a.txt", 10),
            entry("z.txt", 20),
        ];
        entries[0].is_dir = true;

        sort_entries(
            &mut entries,
            Sort {
                key: SortKey::Size,
                reverse: false,
            },
        );
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["..", "a.txt", "z.txt", "b.txt"]);

        sort_entries(
            &mut entries,
            Sort {
                key: SortKey::Size,
                reverse: true,
            },
        );
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["..", "b.txt", "z.txt", "a.txt"]);
    }

    #[test]
    fn search_wraps_and_skips_parent() {
        let entries = vec![
            entry("..", 0),
            entry("alpha.rs", 0),
            entry("beta.txt", 0),
            entry("gamma.rs", 0),
        ];
        let tab = Tab {
            cwd: PathBuf::from("/tmp"),
            entries,
            cursor: 0,
            scroll: 0,
            selected: HashSet::new(),
            filter: String::new(),
            sort: Sort::default(),
            show_hidden: false,
            history: vec![],
            history_idx: 0,
        };
        assert_eq!(tab.find_match("rs", 1, false), Some(1));
        assert_eq!(tab.find_match("rs", 2, false), Some(3));
        assert_eq!(tab.find_match("rs", 0, true), Some(3));
        assert_eq!(tab.find_match("zzz", 0, false), None);
    }
}
