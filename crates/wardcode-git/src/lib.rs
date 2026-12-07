//! WardCode Git integration (D-012), using the `git` program (DL-02).
//!
//! Every commit made by WardCode carries the WardCode co-author trailer.
//! Official builds offer no switch to remove it (D-012).

use std::path::{Path, PathBuf};

use tokio::process::Command;

/// Default co-author (DL-07, D-049). The address is on the reserved `.invalid` domain
/// (RFC 2606): nobody can ever own it, so no stranger's account can claim the team's
/// commits. A real bot account can replace it later.
pub const DEFAULT_COAUTHOR: &str = "WardCode <wardcode@noreply.invalid>";
/// The co-author of commits made when the product was called CodeCrew (D-049): they
/// still count as the team's commits.
pub const LEGACY_COAUTHOR: &str = "CodeCrew <codecrew-bot@users.noreply.github.com>";

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("git is not available: {0}")]
    Unavailable(String),
    #[error("git {command} failed: {message}")]
    Failed { command: String, message: String },
}

/// Commit message with the mandatory co-author trailer.
pub fn commit_message(summary: &str, coauthor: &str) -> String {
    format!("{}\n\nCo-Authored-By: {coauthor}", summary.trim())
}

/// Where snapshots before Worker turns are kept (D-047).
pub const SNAPSHOT_REFS: &str = "refs/wardcode/snapshots";
/// Snapshots kept; older ones are dropped.
pub const SNAPSHOTS_KEPT: usize = 20;

/// The empty tree: the base for a diff when the first commit is WardCode's.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// One changed file. `None` counts mean a binary file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub added: Option<u32>,
    pub removed: Option<u32>,
}

/// Changed files and the patch text (`git diff` format).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Diff {
    pub files: Vec<FileChange>,
    pub patch: String,
}

/// Parse `git diff --numstat` output.
pub fn parse_numstat(text: &str) -> Vec<FileChange> {
    text.lines()
        .filter_map(|l| {
            let mut parts = l.splitn(3, '\t');
            let (a, r, path) = (parts.next()?, parts.next()?, parts.next()?);
            Some(FileChange { path: path.to_string(), added: a.parse().ok(), removed: r.parse().ok() })
        })
        .collect()
}

/// Shallow-clone `url` (optionally one `branch`) into `dest`, which must not exist.
/// Returns the full hash of the cloned commit. Used for skills (D-035).
pub async fn clone_shallow(url: &str, branch: Option<&str>, dest: &Path) -> Result<String, GitError> {
    let mut args: Vec<String> = vec!["clone".into(), "-q".into(), "--depth".into(), "1".into()];
    if let Some(b) = branch {
        args.push("--branch".into());
        args.push(b.into());
    }
    args.push("--".into());
    args.push(url.into());
    args.push(dest.display().to_string());
    let run = |args: Vec<String>, dir: Option<PathBuf>| async move {
        let mut cmd = Command::new("git");
        cmd.args(&args).env("GIT_TERMINAL_PROMPT", "0");
        if let Some(d) = dir {
            cmd.current_dir(d);
        }
        let out = cmd.output().await.map_err(|e| GitError::Unavailable(e.to_string()))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        } else {
            Err(GitError::Failed {
                command: args.join(" "),
                message: String::from_utf8_lossy(&out.stderr).trim().to_string(),
            })
        }
    };
    run(args, None).await?;
    run(vec!["rev-parse".into(), "HEAD".into()], Some(dest.to_path_buf())).await
}

/// A project repository on the host.
#[derive(Debug, Clone)]
pub struct GitRepo {
    dir: PathBuf,
    coauthor: String,
}

/// Folders and files a build or a package manager makes: never committed, never in
/// snapshots. A Node project without .gitignore got its node_modules (10 000 files)
/// committed, and its `.bin` links came back as plain files that no longer ran (live).
pub const GENERATED: [&str; 16] = [
    "node_modules/", "dist/", "build/", ".next/", ".nuxt/", ".vite/", ".svelte-kit/", "coverage/",
    "target/", ".venv/", "venv/", "__pycache__/", "*.pyc", ".pytest_cache/", ".mypy_cache/", ".DS_Store",
];
const EXCLUDE_MARK: &str = "# WardCode: dependencies and build output";

impl GitRepo {
    pub fn new(dir: &Path, coauthor: &str) -> Self {
        Self { dir: dir.to_path_buf(), coauthor: coauthor.to_string() }
    }

    /// The trailers that mark the team's commits: the current one and the one used
    /// under the old name (git ORs several `--grep`).
    fn trailers(&self) -> (String, String) {
        (format!("Co-Authored-By: {}", self.coauthor), format!("Co-Authored-By: {LEGACY_COAUTHOR}"))
    }

    async fn git(&self, args: &[&str]) -> Result<String, GitError> {
        self.git_with_index(args, None).await
    }

    /// Git with a separate index and no line-ending conversion: snapshots must give
    /// files back byte for byte (with `core.autocrlf=true` on Windows, LF would come back as
    /// CRLF and break scripts in the Linux containers).
    async fn git_exact(&self, args: &[&str], index: &Path) -> Result<String, GitError> {
        let mut all = vec!["-c", "core.autocrlf=false", "-c", "core.safecrlf=false"];
        all.extend_from_slice(args);
        self.git_with_index(&all, Some(index)).await
    }

    /// Run git, optionally with a separate index file so the real index is untouched.
    async fn git_with_index(&self, args: &[&str], index: Option<&Path>) -> Result<String, GitError> {
        let mut cmd = Command::new("git");
        // Paths with non-ASCII letters stay readable instead of "\320\277…".
        cmd.args(["-c", "core.quotePath=false"]).args(args).current_dir(&self.dir);
        // Never ask in the terminal (WardCode reads its keys in raw mode, so a password
        // prompt would hang): sign-in goes through the credential manager, or fails.
        cmd.env("GIT_TERMINAL_PROMPT", "0").stdin(std::process::Stdio::null());
        if let Some(i) = index {
            cmd.env("GIT_INDEX_FILE", i);
        }
        let out = cmd
            .output()
            .await
            .map_err(|e| GitError::Unavailable(e.to_string()))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).to_string())
        } else {
            Err(GitError::Failed {
                command: args.join(" "),
                message: String::from_utf8_lossy(&out.stderr).trim().to_string(),
            })
        }
    }

    /// Create the repository if the folder is not one yet, and keep dependencies and
    /// build output out of it (see [`GENERATED`]).
    pub async fn init(&self) -> Result<(), GitError> {
        if !self.dir.join(".git").exists() {
            self.git(&["init", "-q"]).await?;
        }
        self.exclude_generated()?;
        self.untrack_generated().await
    }

    /// A repository that already committed dependencies or build output (before
    /// [`GENERATED`] was excluded) stops tracking them; the files stay on disk and the next
    /// commit records it.
    async fn untrack_generated(&self) -> Result<(), GitError> {
        let specs: Vec<String> = GENERATED
            .iter()
            .map(|g| match g.strip_suffix('/') {
                Some(dir) => format!(":(glob)**/{dir}/**"),
                None => format!(":(glob)**/{g}"),
            })
            .collect();
        let mut args = vec!["ls-files", "--"];
        args.extend(specs.iter().map(String::as_str));
        if self.git(&args).await.unwrap_or_default().trim().is_empty() {
            return Ok(());
        }
        let mut rm = vec!["rm", "-r", "-q", "--cached", "--ignore-unmatch", "--"];
        rm.extend(specs.iter().map(String::as_str));
        self.git(&rm).await.map(|_| ())
    }

    /// Add [`GENERATED`] to `.git/info/exclude` once: local to this repository, so the
    /// project's own files (`.gitignore`) stay as the owner wrote them.
    fn exclude_generated(&self) -> Result<(), GitError> {
        let info = self.dir.join(".git").join("info");
        let file = info.join("exclude");
        let old = std::fs::read_to_string(&file).unwrap_or_default();
        if old.contains(EXCLUDE_MARK) {
            return Ok(());
        }
        let io = |e: std::io::Error| GitError::Failed { command: "write .git/info/exclude".into(), message: e.to_string() };
        std::fs::create_dir_all(&info).map_err(io)?;
        let mut text = old;
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(EXCLUDE_MARK);
        text.push('\n');
        for g in GENERATED {
            text.push_str(g);
            text.push('\n');
        }
        std::fs::write(&file, text).map_err(io)
    }

    /// Short hash and full message of the last commit, or `None` in a repository without commits.
    pub async fn last_commit(&self) -> Result<Option<(String, String)>, GitError> {
        if self.git(&["rev-parse", "--verify", "-q", "HEAD"]).await.is_err() {
            return Ok(None);
        }
        let hash = self.git(&["rev-parse", "--short", "HEAD"]).await?.trim().to_string();
        let message = self.git(&["log", "-1", "--format=%B"]).await?.trim().to_string();
        Ok(Some((hash, message)))
    }

    /// Undo the last commit with a new commit that reverses it (`/undo`): history
    /// is kept, so the undo itself can be undone. Returns the new commit hash.
    pub async fn revert_last(&self) -> Result<String, GitError> {
        let Some((hash, message)) = self.last_commit().await? else {
            return Err(GitError::Failed { command: "revert".into(), message: "there are no commits yet".into() });
        };
        // No line-ending conversion: the reverted files come back byte for byte (D-047).
        if let Err(e) = self.git(&["-c", "core.autocrlf=false", "revert", "--no-commit", "HEAD"]).await {
            let _ = self.git(&["revert", "--abort"]).await;
            return Err(e);
        }
        let subject = message.lines().next().unwrap_or_default();
        let summary = format!("Undo {hash}: {subject}");
        self.git(&["commit", "-q", "-m", &commit_message(&summary, &self.coauthor)]).await?;
        Ok(self.git(&["rev-parse", "--short", "HEAD"]).await?.trim().to_string())
    }

    /// What WardCode changed in the project (`/diff`): from just before its first
    /// commit to the files on disk now, including work not committed yet and new
    /// files (ignored files stay out). Without WardCode commits: changes since the
    /// last commit. The real Git index is not touched.
    pub async fn diff_since_wardcode(&self) -> Result<Diff, GitError> {
        let has_head = self.git(&["rev-parse", "--verify", "-q", "HEAD"]).await.is_ok();
        let (trailer, legacy) = self.trailers();
        let first = if has_head {
            self.git(&["log", "--reverse", "--format=%H", "--fixed-strings", "--grep", &trailer, "--grep", &legacy]).await?
        } else {
            String::new()
        };
        let base = match first.lines().next() {
            Some(h) => match self.git(&["rev-parse", "--verify", "-q", &format!("{h}^")]).await {
                Ok(parent) => parent.trim().to_string(),
                Err(_) => EMPTY_TREE.to_string(),
            },
            None if has_head => "HEAD".to_string(),
            None => EMPTY_TREE.to_string(),
        };
        // A temporary index holding every file on disk, so new files show up too.
        let index = self.dir.join(".git").join("wardcode-diff-index");
        let _ = std::fs::remove_file(&index);
        let result = async {
            if has_head {
                self.git_with_index(&["read-tree", "HEAD"], Some(&index)).await?;
            }
            self.git_with_index(&["add", "-A"], Some(&index)).await?;
            let numstat = self.git_with_index(&["diff", "--cached", "--numstat", &base], Some(&index)).await?;
            let patch = self.git_with_index(&["diff", "--cached", &base], Some(&index)).await?;
            Ok(Diff { files: parse_numstat(&numstat), patch })
        }
        .await;
        let _ = std::fs::remove_file(&index);
        result
    }

    /// The changes of one task (`/diff N`): its latest WardCode commit "Task N: …".
    /// `None` when there is no such commit.
    pub async fn diff_task(&self, task: i64) -> Result<Option<Diff>, GitError> {
        if self.git(&["rev-parse", "--verify", "-q", "HEAD"]).await.is_err() {
            return Ok(None);
        }
        let (trailer, legacy) = self.trailers();
        let log = self.git(&["log", "--format=%H%x09%s", "--fixed-strings", "--grep", &trailer, "--grep", &legacy]).await?;
        let prefix = format!("Task {task}:");
        let Some(hash) =
            log.lines().find_map(|l| l.split_once('\t').filter(|(_, s)| s.starts_with(&prefix)).map(|(h, _)| h))
        else {
            return Ok(None);
        };
        let parent = match self.git(&["rev-parse", "--verify", "-q", &format!("{hash}^")]).await {
            Ok(p) => p.trim().to_string(),
            Err(_) => EMPTY_TREE.to_string(),
        };
        let numstat = self.git(&["diff", "--numstat", &parent, hash]).await?;
        let patch = self.git(&["diff", &parent, hash]).await?;
        Ok(Some(Diff { files: parse_numstat(&numstat), patch }))
    }

    /// Files changed since the last commit (new, modified, deleted; ignored files left
    /// out), each with its text at the last commit (`None` when it did not exist then,
    /// or is not text). Used to check a task's tests without the task's code (D-043).
    pub async fn changes_since_head(&self) -> Result<Vec<(String, Option<String>)>, GitError> {
        let has_head = self.git(&["rev-parse", "--verify", "-q", "HEAD"]).await.is_ok();
        let status = self.git(&["status", "--porcelain=v1", "-z", "-uall"]).await?;
        let mut entries = status.split('\0').filter(|e| !e.is_empty());
        let mut out = Vec::new();
        while let Some(e) = entries.next() {
            let (code, path) = (e.get(..2).unwrap_or(""), e.get(3..).unwrap_or(""));
            let mut paths = vec![path.to_string()];
            // A rename lists the new path, then the old one: both changed.
            if (code.starts_with('R') || code.starts_with('C'))
                && let Some(old) = entries.next()
            {
                paths.push(old.to_string());
            }
            for p in paths {
                let before = if has_head { self.git(&["show", &format!("HEAD:{p}")]).await.ok() } else { None };
                out.push((p, before));
            }
        }
        Ok(out)
    }

    /// Save every file of the project as it is now (ignored files left out) under
    /// `refs/wardcode/snapshots/<name>`: not a commit on the branch, so history and the
    /// real index stay untouched. Only the newest [`SNAPSHOTS_KEPT`] are kept (D-047).
    pub async fn snapshot(&self, name: &str) -> Result<String, GitError> {
        let has_head = self.git(&["rev-parse", "--verify", "-q", "HEAD"]).await.is_ok();
        let index = self.dir.join(".git").join("wardcode-snapshot-index");
        let _ = std::fs::remove_file(&index);
        let result = async {
            if has_head {
                self.git_exact(&["read-tree", "HEAD"], &index).await?;
            }
            self.git_exact(&["add", "-A"], &index).await?;
            let tree = self.git_exact(&["write-tree"], &index).await?.trim().to_string();
            let message = format!("WardCode snapshot: {name}");
            let mut args = vec!["commit-tree", tree.as_str(), "-m", message.as_str()];
            if has_head {
                args.extend(["-p", "HEAD"]);
            }
            let commit = self.git(&args).await?.trim().to_string();
            self.git(&["update-ref", &format!("{SNAPSHOT_REFS}/{name}"), &commit]).await?;
            Ok(commit)
        }
        .await;
        let _ = std::fs::remove_file(&index);
        let commit = result?;
        // Keep the newest ones only.
        let all = self.snapshots().await?;
        for (old, _) in all.iter().take(all.len().saturating_sub(SNAPSHOTS_KEPT)) {
            let _ = self.git(&["update-ref", "-d", &format!("{SNAPSHOT_REFS}/{old}")]).await;
        }
        Ok(commit.chars().take(7).collect())
    }

    /// Saved snapshots, oldest first: (name, short hash).
    pub async fn snapshots(&self) -> Result<Vec<(String, String)>, GitError> {
        let out = self
            .git(&["for-each-ref", "--sort=refname", "--format=%(refname:strip=3) %(objectname:short)", SNAPSHOT_REFS])
            .await?;
        Ok(out
            .lines()
            .filter_map(|l| l.split_once(' ').map(|(n, h)| (n.to_string(), h.to_string())))
            .collect())
    }

    /// Put every file back as it was in snapshot `name` (files made later are deleted;
    /// ignored files are left alone), then forget that snapshot, so the next restore
    /// goes one step further back. The real index and the branch are not touched.
    pub async fn restore_snapshot(&self, name: &str) -> Result<(), GitError> {
        let reference = format!("{SNAPSHOT_REFS}/{name}");
        let index = self.dir.join(".git").join("wardcode-restore-index");
        let _ = std::fs::remove_file(&index);
        let result = async {
            // Files on disk now (not ignored) that the snapshot does not have: made later.
            if self.git(&["rev-parse", "--verify", "-q", "HEAD"]).await.is_ok() {
                self.git_exact(&["read-tree", "HEAD"], &index).await?;
            }
            self.git_exact(&["add", "-A"], &index).await?;
            let now = self.git_exact(&["ls-files"], &index).await?;
            let then = self.git(&["ls-tree", "-r", "--name-only", &reference]).await?;
            let then: std::collections::HashSet<&str> = then.lines().collect();
            for f in now.lines().filter(|f| !then.contains(f)) {
                let _ = std::fs::remove_file(self.dir.join(f));
            }
            let _ = std::fs::remove_file(&index);
            self.git_exact(&["read-tree", &reference], &index).await?;
            self.git_exact(&["checkout-index", "-a", "-f"], &index).await?;
            Ok(())
        }
        .await;
        let _ = std::fs::remove_file(&index);
        result?;
        self.git(&["update-ref", "-d", &reference]).await?;
        Ok(())
    }

    /// Stage everything and commit. Returns the new commit hash, or `None`
    /// when there was nothing to commit.
    pub async fn commit_all(&self, summary: &str) -> Result<Option<String>, GitError> {
        self.git(&["add", "-A"]).await?;
        let status = self.git(&["status", "--porcelain"]).await?;
        if status.trim().is_empty() {
            return Ok(None);
        }
        let message = commit_message(summary, &self.coauthor);
        self.git(&["commit", "-q", "-m", &message]).await?;
        let hash = self.git(&["rev-parse", "--short", "HEAD"]).await?;
        Ok(Some(hash.trim().to_string()))
    }

    // ---------- publishing (D-067): only on the owner's command ----------

    /// The address of the `origin` repository, if one is connected.
    pub async fn remote_url(&self) -> Option<String> {
        self.git(&["remote", "get-url", "origin"]).await.ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }

    /// Connect `url` as `origin` (or change it).
    pub async fn set_remote(&self, url: &str) -> Result<(), GitError> {
        if !is_repo_url(url) {
            return Err(GitError::Failed { command: "remote add".into(), message: format!("\"{url}\" is not a repository address") });
        }
        match self.remote_url().await {
            Some(_) => self.git(&["remote", "set-url", "origin", url]).await.map(|_| ()),
            None => self.git(&["remote", "add", "origin", url]).await.map(|_| ()),
        }
    }

    /// The branch checked out now.
    pub async fn current_branch(&self) -> Result<String, GitError> {
        Ok(self.git(&["rev-parse", "--abbrev-ref", "HEAD"]).await?.trim().to_string())
    }

    /// Send the current branch to `origin` (and track it there).
    pub async fn push(&self) -> Result<String, GitError> {
        let branch = self.current_branch().await?;
        self.git(&["push", "-u", "origin", &branch]).await?;
        Ok(branch)
    }

    /// Send what is checked out to a new branch `branch` on `origin` (for a pull request);
    /// the local branch stays as it is.
    pub async fn push_as(&self, branch: &str) -> Result<(), GitError> {
        self.git(&["push", "origin", &format!("HEAD:refs/heads/{branch}")]).await.map(|_| ())
    }
}

/// Whether `url` looks like a repository address git can push to (and cannot be read
/// as an option of git).
pub fn is_repo_url(url: &str) -> bool {
    let u = url.trim();
    !u.starts_with('-')
        && !u.contains(char::is_whitespace)
        && (u.starts_with("https://") || u.starts_with("ssh://") || u.starts_with("git@") || u.starts_with("file://"))
}
