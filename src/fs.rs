use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_hidden: bool,
    pub is_executable: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub modified: SystemTime,
}

impl FileEntry {
    pub fn is_parent(&self) -> bool {
        self.name == ".."
    }

    pub fn ext(&self) -> &str {
        match self.name.rsplit_once('.') {
            Some((_, ext)) if !ext.is_empty() && !self.name.starts_with('.') => ext,
            _ => "",
        }
    }

    pub fn size_string(&self) -> String {
        human_size(self.size)
    }

    pub fn modified_string(&self) -> String {
        format_time(self.modified)
    }
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "K", "M", "G", "T", "P"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[0])
    } else {
        format!("{:.1}{}", size, UNITS[unit])
    }
}

pub fn format_time(time: SystemTime) -> String {
    let secs = match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(_) => 0,
    };
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400);
    let hour = (secs_of_day / 3600) as u32;
    let minute = ((secs_of_day % 3600) / 60) as u32;
    let (year, month, day) = civil_from_days(days);
    let today = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64 / 86_400)
        .unwrap_or(0);
    let (this_year, _, _) = civil_from_days(today);

    if days == today {
        format!("{:02}:{:02}", hour, minute)
    } else if year == this_year {
        format!("{:02}-{:02}", month, day)
    } else {
        format!("{:04}-{:02}-{:02}", year, month, day)
    }
}

/// Howard Hinnant's civil_from_days algorithm (days since 1970-01-01 -> y/m/d).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + if m <= 2 { 1 } else { 0 }, m as u32, d as u32)
}

pub fn read_entries(path: &Path, show_hidden: bool) -> Result<Vec<FileEntry>> {
    let mut entries = Vec::new();

    if let Some(parent) = path.parent() {
        entries.push(FileEntry {
            name: "..".to_string(),
            path: parent.to_path_buf(),
            is_dir: true,
            is_hidden: false,
            is_executable: false,
            is_symlink: false,
            size: 0,
            modified: SystemTime::now(),
        });
    }

    let children =
        fs::read_dir(path).with_context(|| format!("cannot read {}", path.display()))?;

    for child in children.flatten() {
        let name = child.file_name().to_string_lossy().into_owned();
        let is_hidden = name.starts_with('.');
        if is_hidden && !show_hidden {
            continue;
        }

        let meta = match fs::symlink_metadata(child.path()) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let is_symlink = meta.file_type().is_symlink();
        let is_dir = meta.is_dir()
            || (is_symlink && fs::metadata(child.path()).map(|m| m.is_dir()).unwrap_or(false));
        let size = if is_dir { 0 } else { meta.len() };
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);

        entries.push(FileEntry {
            name,
            path: child.path(),
            is_dir,
            is_hidden,
            is_executable: is_executable(&meta),
            is_symlink,
            size,
            modified,
        });
    }

    Ok(entries)
}

#[cfg(unix)]
fn is_executable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_meta: &fs::Metadata) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_sizes() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1024), "1.0K");
        assert_eq!(human_size(1536), "1.5K");
        assert_eq!(human_size(1024 * 1024), "1.0M");
    }

    #[test]
    fn ext_handles_dotfiles() {
        let base = FileEntry {
            name: "archive.tar.gz".into(),
            path: PathBuf::from("archive.tar.gz"),
            is_dir: false,
            is_hidden: false,
            is_executable: false,
            is_symlink: false,
            size: 0,
            modified: UNIX_EPOCH,
        };
        assert_eq!(base.ext(), "gz");
        let mut dot = base.clone();
        dot.name = ".gitignore".into();
        assert_eq!(dot.ext(), "");
    }
}
