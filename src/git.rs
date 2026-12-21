//! Lightweight git repository detection for the status bar.
//!
//! Reading `.git/HEAD` directly avoids spawning `git` on every frame while
//! still handling normal repos, worktrees and submodules.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    pub root: PathBuf,
    pub branch: String,
}

/// Find the repository containing `cwd` and read its current HEAD.
pub fn repo_for(cwd: &Path) -> Option<Repo> {
    let mut dir = cwd.to_path_buf();
    loop {
        if let Some(git_dir) = git_dir(&dir) {
            if let Some(branch) = head_name(&git_dir) {
                return Some(Repo { root: dir, branch });
            }
        }
        if !dir.pop() {
            break;
        }
    }
    None
}

fn git_dir(dir: &Path) -> Option<PathBuf> {
    let marker = dir.join(".git");
    if marker.is_dir() {
        return Some(marker);
    }
    if marker.is_file() {
        let text = std::fs::read_to_string(marker).ok()?;
        let target = text.lines().next()?.trim().strip_prefix("gitdir:")?.trim();
        let path = Path::new(target);
        return Some(if path.is_absolute() {
            path.to_path_buf()
        } else {
            dir.join(path)
        });
    }
    None
}

fn head_name(git_dir: &Path) -> Option<String> {
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let line = head.lines().next()?.trim();
    if let Some(reference) = line.strip_prefix("ref: ") {
        let reference = reference.trim();
        return if let Some(branch) = reference.strip_prefix("refs/heads/") {
            Some(branch.to_string())
        } else {
            reference.rsplit('/').next().map(str::to_string)
        };
    }
    if line.len() >= 7 && line.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(format!("detached:{}", &line[..7]));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("neofm-git-{tag}-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn detects_branch_in_parent_directory() {
        let root = temp_dir("branch");
        let git = root.join(".git");
        std::fs::create_dir(&git).unwrap();
        std::fs::write(git.join("HEAD"), "ref: refs/heads/feature/test\n").unwrap();
        let nested = root.join("a/b");
        std::fs::create_dir_all(&nested).unwrap();

        let repo = repo_for(&nested).unwrap();
        assert_eq!(repo.root, root);
        assert_eq!(repo.branch, "feature/test");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn detects_detached_head() {
        let root = temp_dir("detached");
        let git = root.join(".git");
        std::fs::create_dir(&git).unwrap();
        std::fs::write(git.join("HEAD"), "0123456789abcdef0123456789abcdef01234567\n").unwrap();
        assert_eq!(repo_for(&root).unwrap().branch, "detached:0123456");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn no_repo_returns_none() {
        assert!(repo_for(Path::new("/")).is_none());
    }
}
