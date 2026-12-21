//! fzf-based pickers: fuzzy file finding and ripgrep content search.
//!
//! Both run the real `fzf` binary inside the embedded terminal. Candidates are
//! fed on stdin from a temporary file and the selection is written to stdout
//! into another temporary file, while fzf draws its UI on the PTY.

use crate::embed;
use anyhow::{anyhow, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Find,
    Grep,
}

pub struct Picker {
    pub session: embed::Session,
    pub kind: Kind,
    pub cwd: PathBuf,
    in_file: PathBuf,
    out_file: PathBuf,
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_file(tag: &str) -> PathBuf {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("neofm-{}-{}-{tag}", std::process::id(), id))
}

/// Fuzzy-find files (and directories) under `cwd`.
pub fn find_files(cwd: &Path, rows: u16, cols: u16, show_hidden: bool) -> Result<Picker> {
    let mut candidates = Vec::new();
    collect(cwd, cwd, show_hidden, 0, &mut candidates);
    if candidates.is_empty() {
        return Err(anyhow!("no files found"));
    }
    let in_file = temp_file("in");
    let out_file = temp_file("out");
    fs::write(&in_file, candidates.join("\n"))
        .with_context(|| format!("cannot write {}", in_file.display()))?;
    let session =
        spawn_fzf(rows, cols, cwd, &in_file, &out_file)?.with_hint("Enter: open · Esc: cancel");
    Ok(Picker {
        session,
        kind: Kind::Find,
        cwd: cwd.to_path_buf(),
        in_file,
        out_file,
    })
}

/// Search file contents with `rg`, then pick a match with fzf.
pub fn grep_files(
    cwd: &Path,
    pattern: &str,
    rows: u16,
    cols: u16,
    show_hidden: bool,
) -> Result<Picker> {
    let mut cmd = Command::new("rg");
    cmd.arg("--line-number")
        .arg("--color=never")
        .arg("--no-heading")
        .arg("--glob=!.git");
    if show_hidden {
        cmd.arg("--hidden");
    }
    let output = cmd
        .arg("--")
        .arg(pattern)
        .arg(cwd)
        .output()
        .context("cannot run rg (install ripgrep for :grep)")?;
    if output.status.code() == Some(1) {
        return Err(anyhow!("no matches for '{pattern}'"));
    }
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(anyhow!(
            "rg failed: {}",
            if detail.is_empty() { "error" } else { &detail }
        ));
    }
    if output.stdout.is_empty() {
        return Err(anyhow!("no matches for '{pattern}'"));
    }
    let in_file = temp_file("in");
    let out_file = temp_file("out");
    fs::write(&in_file, &output.stdout)
        .with_context(|| format!("cannot write {}", in_file.display()))?;
    let session = spawn_fzf(rows, cols, cwd, &in_file, &out_file)?
        .with_hint("Enter: open match at line · Esc: cancel");
    Ok(Picker {
        session,
        kind: Kind::Grep,
        cwd: cwd.to_path_buf(),
        in_file,
        out_file,
    })
}

fn spawn_fzf(
    rows: u16,
    cols: u16,
    cwd: &Path,
    input: &Path,
    output: &Path,
) -> Result<embed::Session> {
    embed::Session::spawn(
        "fzf",
        &["--reverse", "--height=100%", "--no-multi", "--no-info"],
        rows,
        cols,
        cwd,
        Some(input),
        Some(output),
        &[],
    )
    .context("cannot start fzf (install fzf for fuzzy find / grep)")
}

fn collect(dir: &Path, root: &Path, show_hidden: bool, depth: usize, out: &mut Vec<String>) {
    if depth > 10 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') && !show_hidden {
            continue;
        }
        if name == ".git" || name == "target" {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .to_string();
        if kind.is_dir() {
            out.push(format!("{relative}/"));
            collect(&path, root, show_hidden, depth + 1, out);
        } else if kind.is_file() || kind.is_symlink() {
            out.push(relative);
        }
    }
}

impl Picker {
    /// The line fzf wrote to stdout, or `None` if the user cancelled.
    pub fn selection(&self) -> Option<String> {
        let text = std::fs::read_to_string(&self.out_file).ok()?;
        text.lines()
            .next()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
    }
}

impl Drop for Picker {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.in_file);
        let _ = fs::remove_file(&self.out_file);
    }
}
