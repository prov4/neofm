use anyhow::{anyhow, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug)]
pub enum Op {
    Copy { from: PathBuf, to: PathBuf },
    Move { from: PathBuf, to: PathBuf },
    Delete { original: PathBuf, trash: PathBuf },
    Create { path: PathBuf, is_dir: bool },
}

pub fn remove_path(path: &Path) -> Result<()> {
    if path.is_dir() && !path.is_symlink() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
    .with_context(|| format!("cannot remove {}", path.display()))
}

const ARCHIVE_EXTENSIONS: &[&str] = &[
    ".zip", ".tar", ".tgz", ".tar.gz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz", ".tar.zst",
];

/// Whether the file name looks like an archive we know how to extract.
pub fn is_archive(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_lowercase();
    ARCHIVE_EXTENSIONS.iter().any(|ext| name.ends_with(ext))
}

/// Directory name to extract into, e.g. `foo.tar.gz` -> `foo`.
pub fn archive_stem(path: &Path) -> String {
    let mut stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("archive")
        .to_string();
    if stem.ends_with(".tar") {
        stem.truncate(stem.len() - 4);
    }
    if stem.is_empty() {
        "archive".to_string()
    } else {
        stem
    }
}

/// Pick a free destination directory for an extraction.
pub fn unique_extract_dir(name: &str, dir: &Path) -> PathBuf {
    let direct = dir.join(name);
    if !direct.exists() {
        return direct;
    }
    for i in 2..10_000 {
        let candidate = dir.join(format!("{name}-{i}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    direct
}

/// Extract an archive into `dest` using the system `unzip`/`tar` tools.
pub fn extract_archive(archive: &Path, dest: &Path) -> Result<()> {
    fs::create_dir_all(dest).with_context(|| format!("cannot create {}", dest.display()))?;
    let name = archive
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_lowercase();
    let result = if name.ends_with(".zip") {
        Command::new("unzip")
            .arg("-q")
            .arg("-o")
            .arg(archive)
            .arg("-d")
            .arg(dest)
            .status()
    } else {
        // bsdtar and GNU tar both detect gzip/bzip2/xz/zstd from the archive.
        Command::new("tar")
            .arg("-xf")
            .arg(archive)
            .arg("-C")
            .arg(dest)
            .status()
    };
    let status = result.with_context(|| {
        format!(
            "cannot run extractor for {} (unzip/tar required)",
            archive.display()
        )
    })?;
    if !status.success() {
        return Err(anyhow!("extractor failed for {}", archive.display()));
    }
    Ok(())
}

pub fn ensure_parent(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    Ok(())
}

pub fn copy_recursive(src: &Path, dst: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(src)
        .with_context(|| format!("cannot stat {}", src.display()))?;
    ensure_parent(dst)?;
    if meta.is_dir() {
        fs::create_dir_all(dst)?;
        for child in fs::read_dir(src)?.flatten() {
            copy_recursive(&child.path(), &dst.join(child.file_name()))?;
        }
    } else {
        fs::copy(src, dst)
            .with_context(|| format!("cannot copy {} -> {}", src.display(), dst.display()))?;
    }
    Ok(())
}

pub fn move_path(src: &Path, dst: &Path) -> Result<()> {
    ensure_parent(dst)?;
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    copy_recursive(src, dst)?;
    remove_path(src)
}

/// Pick a non-existing destination, e.g. `file (copy).txt` / `dir (copy 2)`.
pub fn unique_destination(src: &Path, dir: &Path) -> PathBuf {
    let fallback = "item";
    let name = src.file_name().and_then(|n| n.to_str()).unwrap_or(fallback);
    let direct = dir.join(name);
    if !direct.exists() {
        return direct;
    }

    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), Some(e.to_string())),
        _ => (name.to_string(), None),
    };

    for i in 1..10_000 {
        let suffix = if i == 1 {
            " (copy)".to_string()
        } else {
            format!(" (copy {i})")
        };
        let candidate = match &ext {
            Some(e) => format!("{stem}{suffix}.{e}"),
            None => format!("{stem}{suffix}"),
        };
        let path = dir.join(candidate);
        if !path.exists() {
            return path;
        }
    }
    direct
}

pub fn copy_sources(sources: &[PathBuf], dest_dir: &Path, undo: &mut Vec<Op>) -> Result<usize> {
    let mut count = 0;
    for src in sources {
        let dst = unique_destination(src, dest_dir);
        copy_recursive(src, &dst)?;
        undo.push(Op::Copy {
            from: src.clone(),
            to: dst,
        });
        count += 1;
    }
    Ok(count)
}

pub fn move_sources(sources: &[PathBuf], dest_dir: &Path, undo: &mut Vec<Op>) -> Result<usize> {
    let mut count = 0;
    for src in sources {
        let dst = unique_destination(src, dest_dir);
        move_path(src, &dst)?;
        undo.push(Op::Move {
            from: src.clone(),
            to: dst,
        });
        count += 1;
    }
    Ok(count)
}

pub fn delete_sources(sources: &[PathBuf], trash_dir: &Path, undo: &mut Vec<Op>) -> Result<usize> {
    fs::create_dir_all(trash_dir)
        .with_context(|| format!("cannot create trash {}", trash_dir.display()))?;
    let mut count = 0;
    for src in sources {
        let dst = unique_destination(src, trash_dir);
        move_path(src, &dst)?;
        undo.push(Op::Delete {
            original: src.clone(),
            trash: dst,
        });
        count += 1;
    }
    Ok(count)
}

pub fn rename_path(from: &Path, to: &Path, undo: &mut Vec<Op>) -> Result<()> {
    ensure_parent(to)?;
    fs::rename(from, to)
        .with_context(|| format!("cannot rename {} -> {}", from.display(), to.display()))?;
    undo.push(Op::Move {
        from: from.to_path_buf(),
        to: to.to_path_buf(),
    });
    Ok(())
}

pub fn create_path(path: &Path, is_dir: bool, undo: &mut Vec<Op>) -> Result<()> {
    if path.exists() {
        anyhow::bail!("{} already exists", path.display());
    }
    ensure_parent(path)?;
    if is_dir {
        fs::create_dir_all(path)?;
    } else {
        fs::File::create(path)?;
    }
    undo.push(Op::Create {
        path: path.to_path_buf(),
        is_dir,
    });
    Ok(())
}

pub fn undo_last(undo: &mut Vec<Op>, redo: &mut Vec<Op>) -> Result<usize> {
    let Some(op) = undo.pop() else {
        return Ok(0);
    };
    match &op {
        Op::Copy { to, .. } => remove_path(to)?,
        Op::Move { from, to } => {
            ensure_parent(from)?;
            move_path(to, from)?;
        }
        Op::Delete { original, trash } => {
            ensure_parent(original)?;
            move_path(trash, original)?;
        }
        Op::Create { path, .. } => remove_path(path)?,
    }
    redo.push(op);
    Ok(1)
}

pub fn redo_last(undo: &mut Vec<Op>, redo: &mut Vec<Op>) -> Result<usize> {
    let Some(op) = redo.pop() else {
        return Ok(0);
    };
    match &op {
        Op::Copy { from, to } => copy_recursive(from, to)?,
        Op::Move { from, to } => move_path(from, to)?,
        Op::Delete { original, trash } => move_path(original, trash)?,
        Op::Create { path, is_dir } => {
            if *is_dir {
                fs::create_dir_all(path)?;
            } else {
                ensure_parent(path)?;
                fs::File::create(path)?;
            }
        }
    }
    undo.push(op);
    Ok(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("neofm-test-{tag}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn copy_move_undo_redo_roundtrip() {
        let root = temp_dir("roundtrip");
        let src = root.join("source.txt");
        fs::write(&src, "hello").unwrap();
        let dest = root.join("dest");
        fs::create_dir(&dest).unwrap();

        let mut undo = Vec::new();
        let mut redo = Vec::new();

        copy_sources(&[src.clone()], &dest, &mut undo).unwrap();
        let copied = dest.join("source.txt");
        assert_eq!(fs::read_to_string(&copied).unwrap(), "hello");

        undo_last(&mut undo, &mut redo).unwrap();
        assert!(!copied.exists());
        redo_last(&mut undo, &mut redo).unwrap();
        assert!(copied.exists());

        move_sources(&[copied.clone()], &root, &mut undo).unwrap();
        assert!(root.join("source (copy).txt").exists());
        undo_last(&mut undo, &mut redo).unwrap();
        assert!(copied.exists());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn archive_helpers() {
        assert!(is_archive(Path::new("foo.zip")));
        assert!(is_archive(Path::new("foo.TAR.GZ")));
        assert!(!is_archive(Path::new("foo.txt")));
        assert_eq!(archive_stem(Path::new("foo.zip")), "foo");
        assert_eq!(archive_stem(Path::new("foo.tar.gz")), "foo");
        assert_eq!(archive_stem(Path::new("foo.tgz")), "foo");

        let root = temp_dir("extract");
        let first = unique_extract_dir("foo", &root);
        assert_eq!(first.file_name().unwrap(), "foo");
        fs::create_dir(&first).unwrap();
        let second = unique_extract_dir("foo", &root);
        assert_eq!(second.file_name().unwrap(), "foo-2");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unique_destination_adds_suffix() {
        let root = temp_dir("unique");
        let src = root.join("note.txt");
        fs::write(&src, "x").unwrap();

        let first = unique_destination(&src, &root);
        assert_eq!(first.file_name().unwrap(), "note (copy).txt");
        fs::write(&first, "x").unwrap();
        let second = unique_destination(&src, &root);
        assert_eq!(second.file_name().unwrap(), "note (copy 2).txt");

        fs::remove_dir_all(root).unwrap();
    }
}
