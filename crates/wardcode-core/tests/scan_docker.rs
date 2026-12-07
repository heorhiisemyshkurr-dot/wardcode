//! bandit in a real Python container (D-046). Needs Docker and the internet (pip):
//!     cargo test -p wardcode-core --test scan_docker -- --ignored
use std::time::Duration;

use wardcode_core::scan::{bandit_command, bandit_issues};
use wardcode_sandbox::docker::{DockerSandbox, docker_available};
use wardcode_sandbox::{Mode, Role, Sandbox, SandboxConfig};

#[tokio::test]
#[ignore = "needs Docker and the internet"]
async fn bandit_installs_itself_and_finds_a_shell_injection() {
    docker_available().await.expect("Docker must be running");
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("run.py"), "import subprocess\n\ndef run(cmd):\n    return subprocess.call(cmd, shell=True)\n").unwrap();
    std::fs::write(dir.path().join("safe.py"), "def add(a, b):\n    return a + b\n").unwrap();
    let sb = DockerSandbox::new(
        SandboxConfig {
            slug: "it-bandit".into(),
            project_dir: dir.path().to_path_buf(),
            mode: Mode::Standard,
            image: "python:3.12".into(),
            extra_mounts: vec![],
            read_only_files: vec![],
            user: wardcode_sandbox::default_user(dir.path()),
            home_dir: None,
        },
        Duration::from_secs(300),
    );
    sb.remove().await.unwrap();
    sb.start().await.unwrap();
    let r = sb.exec(Role::Worker, &bandit_command(&["run.py", "safe.py"])).await.unwrap();
    let issues = bandit_issues(&r.stdout);
    assert!(issues.iter().any(|i| i.title == "Scanner (bandit): B602 at run.py:4"), "{r:?}\n{issues:?}");
    assert!(!issues.iter().any(|i| i.title.contains("safe.py")));
    sb.remove().await.unwrap();
}
