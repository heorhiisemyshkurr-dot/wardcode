//! The without-code check (D-043) in a real container. Needs Docker:
//!     cargo test -p wardcode-core --test verify_docker -- --ignored
use std::time::Duration;

use wardcode_core::verify::{READY_MARK, WorkChange, without_code_script};
use wardcode_sandbox::docker::{DockerSandbox, docker_available};
use wardcode_sandbox::{Mode, Role, Sandbox, SandboxConfig};

#[tokio::test]
#[ignore = "needs Docker"]
async fn the_check_runs_the_tests_on_a_copy_without_the_tasks_code() {
    docker_available().await.expect("Docker must be running");
    let dir = tempfile::tempdir().unwrap();
    let w = |p: &str, t: &str| {
        let f = dir.path().join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, t).unwrap();
    };
    // The task changed calc.sh from "echo 3" to "echo 4", added add.sh, and two tests:
    // a real one, and one that checks nothing.
    w("calc.sh", "echo 4\n");
    w("add.sh", "echo 5\n");
    w("tests/real.sh", "[ \"$(sh calc.sh)\" = 4 ] && [ \"$(sh add.sh)\" = 5 ]\n");
    w("tests/fake.sh", "exit 0\n");
    let sb = DockerSandbox::new(
        SandboxConfig {
            slug: "it-verify".into(),
            project_dir: dir.path().to_path_buf(),
            mode: Mode::Standard,
            image: "debian:bookworm-slim".into(),
            extra_mounts: vec![],
            read_only_files: vec![],
            user: wardcode_sandbox::default_user(dir.path()),
            home_dir: None,
        },
        Duration::from_secs(60),
    );
    sb.remove().await.unwrap();
    sb.start().await.unwrap();

    let calc = WorkChange { path: "calc.sh".into(), before: Some("echo 3\n".into()) };
    let add = WorkChange { path: "add.sh".into(), before: None };
    let code = [&calc, &add];

    // A real test fails without the code: the task may pass.
    let real = sb.exec(Role::Worker, &without_code_script(&code, "sh tests/real.sh").unwrap()).await.unwrap();
    assert!(real.stdout.contains(READY_MARK), "the copy was made: {real:?}");
    assert!(!real.success(), "without the code the real test fails");
    // A test that checks nothing still passes: the task is refused.
    let fake = sb.exec(Role::Worker, &without_code_script(&code, "sh tests/fake.sh").unwrap()).await.unwrap();
    assert!(fake.stdout.contains(READY_MARK) && fake.success(), "{fake:?}");
    // In the copy the old version came back and the new file is gone.
    let copy = sb.exec(Role::Worker, "cat /tmp/ward-check/calc.sh; test -e /tmp/ward-check/add.sh && echo add-still-there || echo add-gone").await.unwrap();
    assert_eq!(copy.stdout, "echo 3\nadd-gone\n");
    // The project itself is untouched.
    assert_eq!(std::fs::read_to_string(dir.path().join("calc.sh")).unwrap(), "echo 4\n");
    assert!(dir.path().join("add.sh").exists());
    sb.remove().await.unwrap();
}

/// Live run 4: the Worker had run `pip install -e .`, so the code was reachable from
/// outside the project folder and real tests "passed without the code" in a copy.
/// In place (snapshot, take the code out, test, restore) that cannot happen.
#[tokio::test]
#[ignore = "needs Docker"]
async fn in_place_the_code_is_really_gone_and_comes_back_byte_for_byte() {
    use wardcode_core::Committer;
    use wardcode_core::adapters::GitCommitter;
    use wardcode_core::verify::without_code_in_place_script;
    docker_available().await.expect("Docker must be running");
    let dir = tempfile::tempdir().unwrap();
    let w = |p: &str, t: &str| {
        let f = dir.path().join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, t).unwrap();
    };
    let git = |args: &[&str]| {
        std::process::Command::new("git").args(args).current_dir(dir.path()).output().unwrap();
    };
    let committer = GitCommitter::init(dir.path(), wardcode_git::DEFAULT_COAUTHOR).await.unwrap();
    git(&["config", "user.name", "T"]);
    git(&["config", "user.email", "t@e.com"]);
    w("calc.sh", "echo 3\n");
    committer.commit("Task 1: calc").await.unwrap();
    // The task: calc.sh now prints 4, plus a test that reaches it by its absolute path,
    // the way an installed package would.
    w("calc.sh", "echo 4\n");
    w("tests/real.sh", "[ \"$(sh /workspace/calc.sh)\" = 4 ]\n");
    let sb = DockerSandbox::new(
        SandboxConfig {
            slug: "it-inplace".into(),
            project_dir: dir.path().to_path_buf(),
            mode: Mode::Standard,
            image: "debian:bookworm-slim".into(),
            extra_mounts: vec![],
            read_only_files: vec![],
            user: wardcode_sandbox::default_user(dir.path()),
            home_dir: None,
        },
        Duration::from_secs(60),
    );
    sb.remove().await.unwrap();
    sb.start().await.unwrap();
    let calc = WorkChange { path: "calc.sh".into(), before: Some("echo 3\n".into()) };

    // The old copy-based check is fooled by the absolute path…
    let copy = sb.exec(Role::Worker, &without_code_script(&[&calc], "sh tests/real.sh").unwrap()).await.unwrap();
    assert!(copy.success(), "in a copy the real code is still reached: {copy:?}");
    // …in place it is not: without the code the real test fails.
    committer.snapshot("check").await.unwrap().unwrap();
    let r = sb.exec(Role::Worker, &without_code_in_place_script(&[&calc], "sh tests/real.sh").unwrap()).await.unwrap();
    committer.restore_snapshot("check").await.unwrap();
    assert!(r.stdout.contains(READY_MARK) && !r.success(), "{r:?}");
    // And everything is back exactly as it was.
    assert_eq!(std::fs::read(dir.path().join("calc.sh")).unwrap(), b"echo 4\n");
    assert!(dir.path().join("tests/real.sh").exists());
    sb.remove().await.unwrap();
}
