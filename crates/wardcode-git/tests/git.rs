use wardcode_git::{DEFAULT_COAUTHOR, GitRepo, commit_message};

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").args(args).current_dir(dir).output().unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

async fn repo() -> (tempfile::TempDir, GitRepo) {
    let dir = tempfile::tempdir().unwrap();
    let repo = GitRepo::new(dir.path(), DEFAULT_COAUTHOR);
    repo.init().await.unwrap();
    git(dir.path(), &["config", "user.name", "Test User"]);
    git(dir.path(), &["config", "user.email", "test@example.com"]);
    (dir, repo)
}

#[test]
fn message_always_has_wardcode_coauthor() {
    let m = commit_message("Task 1: add parser", DEFAULT_COAUTHOR);
    assert!(m.starts_with("Task 1: add parser\n\n"));
    assert!(m.ends_with(&format!("Co-Authored-By: {DEFAULT_COAUTHOR}")));
}

#[tokio::test]
async fn init_creates_repository_once() {
    let (dir, repo) = repo().await;
    assert!(dir.path().join(".git").exists());
    repo.init().await.unwrap();
}

#[tokio::test]
async fn commit_records_all_changes_with_coauthor() {
    let (dir, repo) = repo().await;
    std::fs::write(dir.path().join("a.txt"), "hello").unwrap();
    let hash = repo.commit_all("Task 1: hello file").await.unwrap();
    assert!(hash.is_some());
    let body = git(dir.path(), &["log", "-1", "--format=%B"]);
    assert!(body.contains("Task 1: hello file"));
    assert!(body.contains(&format!("Co-Authored-By: {DEFAULT_COAUTHOR}")));
    assert_eq!(git(dir.path(), &["status", "--porcelain"]).trim(), "");
}

#[tokio::test]
async fn revert_last_undoes_the_change_and_keeps_history() {
    let (dir, repo) = repo().await;
    assert_eq!(repo.last_commit().await.unwrap(), None);
    std::fs::write(dir.path().join("a.txt"), "v1").unwrap();
    repo.commit_all("Task 1: first").await.unwrap();
    std::fs::write(dir.path().join("a.txt"), "v2").unwrap();
    let second = repo.commit_all("Task 2: second").await.unwrap().unwrap();

    let undo = repo.revert_last().await.unwrap();
    assert_eq!(std::fs::read_to_string(dir.path().join("a.txt")).unwrap(), "v1");
    let (hash, message) = repo.last_commit().await.unwrap().unwrap();
    assert_eq!(hash, undo);
    assert!(message.starts_with(&format!("Undo {second}: Task 2: second")), "{message}");
    assert!(message.contains(&format!("Co-Authored-By: {DEFAULT_COAUTHOR}")));
    assert_eq!(git(dir.path(), &["rev-list", "--count", "HEAD"]).trim(), "3");
}

#[tokio::test]
async fn revert_without_commits_is_an_error() {
    let (_dir, repo) = repo().await;
    assert!(repo.revert_last().await.unwrap_err().to_string().contains("no commits"));
}

#[tokio::test]
async fn commit_without_changes_returns_none() {
    let (dir, repo) = repo().await;
    std::fs::write(dir.path().join("a.txt"), "hello").unwrap();
    repo.commit_all("first").await.unwrap();
    assert_eq!(repo.commit_all("second").await.unwrap(), None);
}

#[test]
fn numstat_is_parsed_with_binary_files() {
    use wardcode_git::{FileChange, parse_numstat};
    let f = parse_numstat("3\t1\tsrc/app.py\n-\t-\tlogo.png\n");
    assert_eq!(f[0], FileChange { path: "src/app.py".into(), added: Some(3), removed: Some(1) });
    assert_eq!(f[1], FileChange { path: "logo.png".into(), added: None, removed: None });
}

#[tokio::test]
async fn diff_covers_wardcode_commits_and_work_in_progress_but_not_older_history() {
    let (dir, repo) = repo().await;
    // The owner's own code before WardCode.
    std::fs::write(dir.path().join("old.txt"), "mine\n").unwrap();
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "my code"]);
    // Task 1, committed by WardCode.
    std::fs::write(dir.path().join("calc.py"), "a\nb\n").unwrap();
    repo.commit_all("Task 1: calc").await.unwrap();
    // Work in progress: a changed file and a new, untracked one.
    std::fs::write(dir.path().join("calc.py"), "a\nB\n").unwrap();
    std::fs::write(dir.path().join("test_calc.py"), "t\n").unwrap();

    let d = repo.diff_since_wardcode().await.unwrap();
    let paths: Vec<&str> = d.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["calc.py", "test_calc.py"], "old.txt was there before WardCode");
    assert_eq!((d.files[0].added, d.files[0].removed), (Some(2), Some(0)));
    assert!(d.patch.contains("+B") && d.patch.contains("+t"));
    // The real index is untouched: the new file is still untracked.
    assert!(git(dir.path(), &["status", "--porcelain"]).contains("?? test_calc.py"));
    assert!(!dir.path().join(".git").join("wardcode-diff-index").exists());
}

#[tokio::test]
async fn diff_in_an_empty_repository_shows_new_files() {
    let (dir, repo) = repo().await;
    assert!(repo.diff_since_wardcode().await.unwrap().files.is_empty());
    std::fs::write(dir.path().join("новый.txt"), "x\n").unwrap();
    let d = repo.diff_since_wardcode().await.unwrap();
    assert_eq!(d.files[0].path, "новый.txt", "non-ASCII names are readable");
}

#[tokio::test]
async fn diff_of_one_task() {
    let (dir, repo) = repo().await;
    std::fs::write(dir.path().join("a.txt"), "1\n").unwrap();
    repo.commit_all("Task 1: a").await.unwrap();
    std::fs::write(dir.path().join("b.txt"), "2\n").unwrap();
    repo.commit_all("Task 12: b").await.unwrap();
    let one = repo.diff_task(1).await.unwrap().unwrap();
    assert_eq!(one.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["a.txt"]);
    let twelve = repo.diff_task(12).await.unwrap().unwrap();
    assert_eq!(twelve.files[0].path, "b.txt", "Task 1 does not match Task 12");
    assert_eq!(repo.diff_task(7).await.unwrap(), None);
}

#[tokio::test]
async fn shallow_clone_returns_the_commit() {
    let (src, repo) = repo().await;
    std::fs::write(src.path().join("SKILL.md"), "---\nname: demo\n---\nhi").unwrap();
    repo.commit_all("add skill").await.unwrap();
    let head = git(src.path(), &["rev-parse", "HEAD"]).trim().to_string();
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("clone");
    let url = format!("file://{}", src.path().display().to_string().replace('\\', "/"));
    let commit = wardcode_git::clone_shallow(&url, None, &dest).await.unwrap();
    assert_eq!(commit, head);
    assert!(dest.join("SKILL.md").exists());
    let missing = wardcode_git::clone_shallow("file:///no/such/repo", None, &out.path().join("x")).await;
    assert!(missing.is_err());
}

#[tokio::test]
async fn changes_since_head_list_new_modified_and_deleted_files_with_their_old_text() {
    let (dir, repo) = repo().await;
    std::fs::write(dir.path().join("calc.py"), "old\n").unwrap();
    std::fs::write(dir.path().join("gone.py"), "bye\n").unwrap();
    repo.commit_all("Task 1: base").await.unwrap();
    std::fs::write(dir.path().join("calc.py"), "new\n").unwrap();
    std::fs::remove_file(dir.path().join("gone.py")).unwrap();
    std::fs::create_dir_all(dir.path().join("tests")).unwrap();
    std::fs::write(dir.path().join("tests/test_calc.py"), "t\n").unwrap();
    let mut c = repo.changes_since_head().await.unwrap();
    c.sort();
    assert_eq!(
        c,
        [
            ("calc.py".to_string(), Some("old\n".to_string())),
            ("gone.py".to_string(), Some("bye\n".to_string())),
            ("tests/test_calc.py".to_string(), None),
        ]
    );
}

#[tokio::test]
async fn before_the_first_commit_every_file_is_new() {
    let (dir, repo) = repo().await;
    std::fs::write(dir.path().join("a.py"), "x\n").unwrap();
    assert_eq!(repo.changes_since_head().await.unwrap(), [("a.py".to_string(), None)]);
}

#[tokio::test]
async fn a_snapshot_brings_files_back_and_leaves_history_alone() {
    let (dir, repo) = repo().await;
    std::fs::write(dir.path().join("calc.py"), "good\n").unwrap();
    repo.commit_all("Task 1: calc").await.unwrap();
    std::fs::write(dir.path().join("wip.py"), "half done\n").unwrap(); // uncommitted work
    let head = git(dir.path(), &["rev-parse", "HEAD"]);
    repo.snapshot("turn-0001").await.unwrap();

    // The Worker's turn wrecks things: rewrites, deletes, adds junk.
    std::fs::write(dir.path().join("calc.py"), "broken\n").unwrap();
    std::fs::remove_file(dir.path().join("wip.py")).unwrap();
    std::fs::write(dir.path().join("junk.py"), "x\n").unwrap();

    repo.restore_snapshot("turn-0001").await.unwrap();
    assert_eq!(std::fs::read_to_string(dir.path().join("calc.py")).unwrap(), "good\n");
    assert_eq!(std::fs::read_to_string(dir.path().join("wip.py")).unwrap(), "half done\n", "uncommitted work is back too");
    assert!(!dir.path().join("junk.py").exists(), "files made later are gone");
    assert_eq!(git(dir.path(), &["rev-parse", "HEAD"]), head, "no new commit");
    assert!(git(dir.path(), &["status", "--porcelain"]).contains("?? wip.py"), "the real index is untouched");
    assert!(repo.snapshots().await.unwrap().is_empty(), "the used snapshot is forgotten");
}

/// Restoring a snapshot that is not there must fail before it touches anything. The
/// restore works by deleting the files the snapshot does not have and then writing the
/// snapshot's own over the rest: if the name is read after the deleting instead of
/// before, a wrong name wipes the project and reports success. `/rewind` passes a name
/// it read a moment earlier, so a second `/rewind` on a forgotten snapshot is exactly
/// how that would happen.
#[tokio::test]
async fn restoring_a_snapshot_that_is_not_there_changes_no_file() {
    let (dir, repo) = repo().await;
    std::fs::write(dir.path().join("calc.py"), "good\n").unwrap();
    repo.commit_all("Task 1: calc").await.unwrap();
    std::fs::write(dir.path().join("wip.py"), "half done\n").unwrap();

    let err = repo.restore_snapshot("turn-0007").await.unwrap_err();
    assert!(!err.to_string().is_empty(), "it says something: {err}");
    assert_eq!(std::fs::read_to_string(dir.path().join("calc.py")).unwrap(), "good\n");
    assert_eq!(std::fs::read_to_string(dir.path().join("wip.py")).unwrap(), "half done\n", "uncommitted work is still there");

    // The same after a real snapshot has been used up, which is when it happens.
    repo.snapshot("turn-0001").await.unwrap();
    repo.restore_snapshot("turn-0001").await.unwrap();
    assert!(repo.restore_snapshot("turn-0001").await.is_err(), "a used snapshot is gone, not restored again");
    assert_eq!(std::fs::read_to_string(dir.path().join("wip.py")).unwrap(), "half done\n");
}

#[tokio::test]
async fn only_the_newest_snapshots_are_kept() {
    let (dir, repo) = repo().await;
    std::fs::write(dir.path().join("a.py"), "1\n").unwrap();
    for n in 1..=(wardcode_git::SNAPSHOTS_KEPT + 3) {
        repo.snapshot(&format!("turn-{n:04}")).await.unwrap();
    }
    let names: Vec<String> = repo.snapshots().await.unwrap().into_iter().map(|(n, _)| n).collect();
    assert_eq!(names.len(), wardcode_git::SNAPSHOTS_KEPT);
    assert_eq!(names[0], "turn-0004");
}

#[tokio::test]
async fn snapshots_keep_line_endings_byte_for_byte() {
    let (dir, repo) = repo().await;
    git(dir.path(), &["config", "core.autocrlf", "true"]); // as on many Windows machines
    std::fs::write(dir.path().join("run.sh"), "echo unix\n").unwrap();
    std::fs::write(dir.path().join("win.bat"), "echo win\r\n").unwrap();
    repo.snapshot("turn-0001").await.unwrap();
    std::fs::write(dir.path().join("run.sh"), "broken\n").unwrap();
    std::fs::write(dir.path().join("win.bat"), "broken\n").unwrap();
    repo.restore_snapshot("turn-0001").await.unwrap();
    assert_eq!(std::fs::read(dir.path().join("run.sh")).unwrap(), b"echo unix\n");
    assert_eq!(std::fs::read(dir.path().join("win.bat")).unwrap(), b"echo win\r\n");
}

#[tokio::test]
async fn undo_keeps_line_endings_byte_for_byte() {
    let (dir, repo) = repo().await;
    git(dir.path(), &["config", "core.autocrlf", "true"]);
    std::fs::write(dir.path().join("run.sh"), "echo one\n").unwrap();
    repo.commit_all("Task 1: one").await.unwrap();
    std::fs::write(dir.path().join("run.sh"), "echo two\n").unwrap();
    repo.commit_all("Task 2: two").await.unwrap();
    repo.revert_last().await.unwrap();
    assert_eq!(std::fs::read(dir.path().join("run.sh")).unwrap(), b"echo one\n");
}

#[tokio::test]
async fn commits_made_under_the_old_name_still_count_as_the_teams() {
    use wardcode_git::LEGACY_COAUTHOR;
    let (dir, repo) = repo().await;
    std::fs::write(dir.path().join("a.txt"), "1\n").unwrap();
    // A commit from before the rename (D-049), with the CodeCrew trailer.
    let old = GitRepo::new(dir.path(), LEGACY_COAUTHOR);
    old.commit_all("Task 3: old").await.unwrap();
    let three = repo.diff_task(3).await.unwrap().expect("found by the old trailer");
    assert_eq!(three.files[0].path, "a.txt");
}

#[tokio::test]
async fn dependencies_and_build_output_are_never_committed() {
    let (dir, repo) = repo().await;
    let d = dir.path();
    for f in ["node_modules/vitest/index.js", "dist/index.html", "src/__pycache__/a.pyc", "app.js"] {
        std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
        std::fs::write(d.join(f), "x").unwrap();
    }
    repo.commit_all("Task 1: app").await.unwrap().unwrap();
    assert_eq!(git(d, &["ls-files"]).trim(), "app.js");
    // Once only, and the owner's own exclude lines stay.
    let exclude = d.join(".git/info/exclude");
    let before = std::fs::read_to_string(&exclude).unwrap();
    repo.init().await.unwrap();
    assert_eq!(std::fs::read_to_string(&exclude).unwrap(), before);
    assert_eq!(before.matches("node_modules/").count(), 1);
    assert!(!d.join(".gitignore").exists(), "the project's files are not touched");
    assert!(repo.changes_since_head().await.unwrap().is_empty(), "the task check ignores them too");
}

#[tokio::test]
async fn an_existing_repository_gets_the_exclusions_too() {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q"]);
    std::fs::write(dir.path().join(".git/info/exclude"), "# mine\nsecret.txt").unwrap();
    GitRepo::new(dir.path(), DEFAULT_COAUTHOR).init().await.unwrap();
    let text = std::fs::read_to_string(dir.path().join(".git/info/exclude")).unwrap();
    assert!(text.starts_with("# mine\nsecret.txt\n# WardCode"), "{text}");
    assert!(text.contains("\nnode_modules/\n"));
}

#[tokio::test]
async fn dependencies_committed_before_are_no_longer_tracked() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    git(d, &["init", "-q"]);
    git(d, &["config", "user.name", "Test User"]);
    git(d, &["config", "user.email", "test@example.com"]);
    for f in ["node_modules/a/index.js", "web/node_modules/b.js", "app.js"] {
        std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
        std::fs::write(d.join(f), "x").unwrap();
    }
    git(d, &["add", "-A"]);
    git(d, &["commit", "-q", "-m", "old"]);
    let repo = GitRepo::new(d, DEFAULT_COAUTHOR);
    repo.init().await.unwrap();
    assert!(d.join("node_modules/a/index.js").exists(), "the files stay");
    repo.commit_all("Task 2: tidy").await.unwrap().unwrap();
    assert_eq!(git(d, &["ls-files"]).trim(), "app.js");
}
