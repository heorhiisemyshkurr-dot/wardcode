//! Background commands in a real container (D-066). Needs Docker:
//!     cargo test -p wardcode-core --test background_docker -- --ignored
use std::time::Duration;

use wardcode_core::background::{parse_status, start_script, status_script, stop_script};
use wardcode_sandbox::docker::{DockerSandbox, docker_available};
use wardcode_sandbox::{Mode, Role, Sandbox, SandboxConfig};

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_server_keeps_running_prints_and_stops_with_its_children() {
    docker_available().await.expect("Docker must be running");
    let dir = tempfile::tempdir().unwrap();
    let sb = DockerSandbox::new(
        SandboxConfig {
            slug: "it-background".into(),
            project_dir: dir.path().to_path_buf(),
            mode: Mode::Standard,
            image: "node:22".into(),
            extra_mounts: vec![],
            read_only_files: vec![],
            user: wardcode_sandbox::default_user(dir.path()),
            home_dir: None,
        },
        Duration::from_secs(60),
    );
    sb.remove().await.unwrap();
    sb.start().await.unwrap();
    // A server that runs a child of its own, as npm runs vite.
    let server = "node -e \"require('http').createServer((q,r)=>r.end('hi')).listen(5173,()=>console.log('ready on 5173'))\" & wait";
    let started = std::time::Instant::now();
    let r = sb.exec(Role::Worker, &start_script(1, server)).await.unwrap();
    assert!(r.success(), "{r:?}");
    assert!(started.elapsed() < Duration::from_secs(10), "starting returns at once: {:?}", started.elapsed());
    tokio::time::sleep(Duration::from_secs(2)).await;
    let (running, output) = parse_status(&sb.exec(Role::Worker, &status_script(1)).await.unwrap().stdout);
    assert!(running, "{output}");
    assert!(output.contains("ready on 5173"), "{output}");
    let curl = sb.exec(Role::Worker, "node -e \"fetch('http://localhost:5173').then(r=>r.text()).then(console.log)\"").await.unwrap();
    assert_eq!(curl.stdout.trim(), "hi", "{curl:?}");
    sb.exec(Role::Worker, &stop_script(1)).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let (running, _) = parse_status(&sb.exec(Role::Worker, &status_script(1)).await.unwrap().stdout);
    assert!(!running, "stopped");
    let left = sb.exec(Role::Worker, "node -e \"fetch('http://localhost:5173').then(()=>console.log('up'),()=>console.log('down'))\"").await.unwrap();
    assert_eq!(left.stdout.trim(), "down", "the child server stopped too: {left:?}");
    sb.remove().await.unwrap();
}
