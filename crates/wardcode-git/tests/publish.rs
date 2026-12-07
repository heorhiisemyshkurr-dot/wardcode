use wardcode_git::{DEFAULT_COAUTHOR, GitRepo, is_repo_url};

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").args(args).current_dir(dir).output().unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// A project with one commit, and an empty "GitHub" repository next to it.
async fn project_and_remote() -> (tempfile::TempDir, tempfile::TempDir, GitRepo, String) {
    let dir = tempfile::tempdir().unwrap();
    let repo = GitRepo::new(dir.path(), DEFAULT_COAUTHOR);
    repo.init().await.unwrap();
    git(dir.path(), &["config", "user.name", "Test User"]);
    git(dir.path(), &["config", "user.email", "test@example.com"]);
    std::fs::write(dir.path().join("a.txt"), "hello").unwrap();
    repo.commit_all("Task 1: hello").await.unwrap();
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "-q", "--bare"]);
    let url = format!("file:///{}", remote.path().display().to_string().replace('\\', "/").trim_start_matches('/'));
    (dir, remote, repo, url)
}

#[tokio::test]
async fn a_project_is_connected_and_sent_to_its_repository() {
    let (_dir, remote, repo, url) = project_and_remote().await;
    assert_eq!(repo.remote_url().await, None);
    repo.set_remote(&url).await.unwrap();
    assert_eq!(repo.remote_url().await.as_deref(), Some(url.as_str()));
    let branch = repo.push().await.unwrap();
    assert!(git(remote.path(), &["log", "--format=%s", &branch]).contains("Task 1: hello"));
    // Connecting another address replaces the first.
    repo.set_remote("https://github.com/someone/other.git").await.unwrap();
    assert_eq!(repo.remote_url().await.as_deref(), Some("https://github.com/someone/other.git"));
}

#[tokio::test]
async fn work_goes_to_a_new_branch_for_a_pull_request() {
    let (_dir, remote, repo, url) = project_and_remote().await;
    repo.set_remote(&url).await.unwrap();
    let local = repo.current_branch().await.unwrap();
    repo.push_as("wardcode/20261130-120000").await.unwrap();
    assert!(git(remote.path(), &["branch", "--list"]).contains("wardcode/20261130-120000"));
    assert_eq!(repo.current_branch().await.unwrap(), local, "the local branch stays");
}

#[tokio::test]
async fn a_push_never_waits_for_a_password_in_the_terminal() {
    let (_dir, _remote, repo, _) = project_and_remote().await;
    // A repository that would ask for a sign-in: git fails instead of prompting (the
    // terminal is WardCode's), so the command ends.
    repo.set_remote("https://127.0.0.1:9/nobody/nothing.git").await.unwrap();
    let started = std::time::Instant::now();
    assert!(repo.push().await.is_err());
    assert!(started.elapsed() < std::time::Duration::from_secs(30));
}

#[test]
fn only_repository_addresses_are_taken() {
    for ok in ["https://github.com/a/b.git", "git@github.com:a/b.git", "ssh://git@host/a.git", "file:///tmp/x"] {
        assert!(is_repo_url(ok), "{ok}");
    }
    for bad in ["", "--upload-pack=evil", "github.com/a/b", "https://x y", "new"] {
        assert!(!is_repo_url(bad), "{bad}");
    }
}
