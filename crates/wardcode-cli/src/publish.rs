//! Publishing a project on GitHub (D-067): `/push` and `/pr`, only on the owner's command.
//! The agents never send anything out. Git signs in through the owner's credential
//! manager; a new repository and pull requests need the GitHub CLI (`gh`), signed in.

use std::path::Path;

use wardcode_git::GitRepo;

use crate::i18n::{tr, trf};

/// What `/push` was asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushTarget {
    /// The repository already connected.
    Connected,
    /// Connect this address first.
    Url(String),
    /// Make a new private repository on GitHub.
    New,
}

/// `/push`, `/push new`, `/push <address>`.
pub fn push_target(arg: &str) -> Result<PushTarget, String> {
    match arg.trim() {
        "" => Ok(PushTarget::Connected),
        "new" => Ok(PushTarget::New),
        url if wardcode_git::is_repo_url(url) => Ok(PushTarget::Url(url.to_string())),
        other => Err(format!("\"{other}\" is not a repository address (https://github.com/you/repo.git) or \"new\"")),
    }
}

/// The branch a pull request is sent from: `wardcode/<date>-<time>`.
pub fn pr_branch(now: chrono_like::Stamp) -> String {
    format!("wardcode/{now}")
}

/// The text of a pull request: what the team did, task by task.
pub fn pr_body(accepted: &[(i64, String)]) -> String {
    let mut s = String::from("Built by the WardCode team (Boss, Worker, Security): every task was tested and attacked by Security before it was accepted.\n");
    if accepted.is_empty() {
        s.push_str("\nNo accepted tasks yet.\n");
    } else {
        s.push_str("\nAccepted tasks:\n");
        for (id, title) in accepted {
            s.push_str(&format!("- #{id} {title}\n"));
        }
    }
    s
}

/// A short, sortable time stamp for branch names, without a date library.
pub mod chrono_like {
    /// `YYYYMMDD-HHMMSS` (UTC).
    #[derive(Debug, Clone, Copy)]
    pub struct Stamp(pub u64);

    impl std::fmt::Display for Stamp {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            let secs = self.0;
            let (days, rest) = (secs / 86_400, secs % 86_400);
            // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
            let z = days as i64 + 719_468;
            let era = z.div_euclid(146_097);
            let doe = z.rem_euclid(146_097);
            let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let day = doy - (153 * mp + 2) / 5 + 1;
            let month = if mp < 10 { mp + 3 } else { mp - 9 };
            let year = yoe + era * 400 + i64::from(month <= 2);
            write!(f, "{year:04}{month:02}{day:02}-{:02}{:02}{:02}", rest / 3_600, rest % 3_600 / 60, rest % 60)
        }
    }

    pub fn now() -> Stamp {
        Stamp(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0))
    }
}

/// Run the GitHub CLI in `dir`; its output, or what went wrong in plain words.
async fn gh(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = tokio::process::Command::new("gh")
        .args(args)
        .current_dir(dir)
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|_| {
            tr("the GitHub CLI (gh) is not installed: get it at https://cli.github.com, then run gh auth login").to_string()
        })?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// `/push`: send the project's commits to its repository; what was done.
pub async fn push(dir: &Path, coauthor: &str, target: PushTarget, name: &str) -> Result<String, String> {
    let repo = GitRepo::new(dir, coauthor);
    match target {
        PushTarget::New => {
            if let Some(url) = repo.remote_url().await {
                return Err(trf("the project is already connected to {url}: use /push", &[("url", &url)]));
            }
            let dir_text = dir.display().to_string();
            gh(dir, &["repo", "create", name, "--private", "--source", &dir_text, "--remote", "origin", "--push"]).await?;
            let url = repo.remote_url().await.unwrap_or_default();
            Ok(trf("Made the private repository {url} and sent the project there.", &[("url", &url)]))
        }
        PushTarget::Url(url) => {
            repo.set_remote(&url).await.map_err(|e| e.to_string())?;
            let branch = repo.push().await.map_err(|e| e.to_string())?;
            Ok(trf("Connected {url} and sent the branch {branch} there.", &[("url", &url), ("branch", &branch)]))
        }
        PushTarget::Connected => {
            let Some(url) = repo.remote_url().await else {
                return Err(tr("no repository is connected yet: /push new makes a private one on GitHub, /push <address> uses yours").into());
            };
            let branch = repo.push().await.map_err(|e| e.to_string())?;
            Ok(trf("Sent the branch {branch} to {url}.", &[("branch", &branch), ("url", &url)]))
        }
    }
}

/// `/pr`: send the work to a new branch and open a pull request into the repository's
/// main branch; the pull request's address.
pub async fn pull_request(dir: &Path, coauthor: &str, title: &str, accepted: &[(i64, String)]) -> Result<String, String> {
    let repo = GitRepo::new(dir, coauthor);
    if repo.remote_url().await.is_none() {
        return Err(tr("no repository is connected yet: /push new or /push <address> first").into());
    }
    let base = gh(dir, &["repo", "view", "--json", "defaultBranchRef", "--jq", ".defaultBranchRef.name"]).await?;
    if base.is_empty() {
        return Err(tr("the repository has no main branch yet: send the project with /push first").into());
    }
    let branch = pr_branch(chrono_like::now());
    repo.push_as(&branch).await.map_err(|e| e.to_string())?;
    let body = pr_body(accepted);
    gh(dir, &["pr", "create", "--base", &base, "--head", &branch, "--title", title, "--body", &body]).await
}
