//! Real Docker tests for the stage 4 acceptance criteria (ROADMAP).
//! They need a running Docker engine, so they are ignored by default:
//!     cargo test -p wardcode-sandbox -- --ignored

use std::time::Duration;

use wardcode_sandbox::docker::{DockerSandbox, docker_available};
use wardcode_sandbox::{Mode, Role, Sandbox, SandboxConfig, container_name};

async fn sandbox(mode: Mode, slug: &str) -> (tempfile::TempDir, DockerSandbox) {
    docker_available().await.expect("Docker must be running for these tests");
    let dir = tempfile::tempdir().unwrap();
    let sb = DockerSandbox::new(
        SandboxConfig {
            slug: slug.into(),
            project_dir: dir.path().to_path_buf(),
            mode,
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
    (dir, sb)
}

/// What `docker inspect` says about a container: `Some(true)` running, `Some(false)`
/// there but stopped, `None` gone.
async fn state(name: &str) -> Option<bool> {
    let out = tokio::process::Command::new("docker")
        .args(["inspect", "-f", "{{.State.Running}}", name])
        .output()
        .await
        .unwrap();
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim() == "true")
}

/// D-089. Five finished runs left 17 containers running on the owner's machine. The end
/// of a run now stops them, and stopping is not removing: the next start is the same
/// container, with the pytest and the node_modules the run installed still in it, which
/// is what `/resume` needs.
#[tokio::test]
#[ignore = "needs Docker"]
async fn a_finished_run_stops_its_containers_and_the_next_start_gets_them_back() {
    let (_dir, sb) = sandbox(Mode::Standard, "it-stop").await;
    // Something that lives in the container alone, not in the mounted project folder:
    // this is what would be lost if the containers were removed instead of stopped.
    let w = sb.exec(Role::Worker, "echo installed > /tmp/tool && cat /tmp/tool").await.unwrap();
    assert!(w.success(), "{w:?}");
    for role in Role::ALL {
        assert_eq!(state(&container_name("it-stop", role)).await, Some(true), "{role:?} runs during the run");
    }

    Sandbox::stop(&sb).await.unwrap();
    for role in Role::ALL {
        assert_eq!(state(&container_name("it-stop", role)).await, Some(false), "{role:?} is stopped, not removed");
    }

    sb.start().await.unwrap();
    for role in Role::ALL {
        assert_eq!(state(&container_name("it-stop", role)).await, Some(true), "{role:?} runs again");
    }
    let back = sb.exec(Role::Worker, "cat /tmp/tool").await.unwrap();
    assert_eq!(back.stdout.trim(), "installed", "the same container, not a new one: {back:?}");
    // Stopping a container that is already stopped, or one that was never there, is
    // not an error: the run is over either way.
    Sandbox::stop(&sb).await.unwrap();
    Sandbox::stop(&sb).await.unwrap();

    sb.remove().await.unwrap();
    assert_eq!(state(&container_name("it-stop", Role::Worker)).await, None, "remove is still removal");
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn worker_writes_and_everyone_reads() {
    let (_dir, sb) = sandbox(Mode::Standard, "it-rw").await;
    sb.write_file(Role::Worker, "src/app.txt", "hello").await.unwrap();
    for role in Role::ALL {
        assert_eq!(sb.read_file(role, "src/app.txt").await.unwrap(), "hello");
    }
    sb.remove().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn boss_and_security_cannot_change_project_even_as_root() {
    for mode in [Mode::Standard, Mode::Maximum] {
        let (_dir, sb) = sandbox(mode, &format!("it-ro-{}", mode.id())).await;
        sb.write_file(Role::Worker, "src/app.txt", "original").await.unwrap();
        for role in [Role::Boss, Role::Security] {
            let r = sb.exec(role, "echo hacked > src/app.txt").await.unwrap();
            assert!(!r.success(), "{role:?} in {mode:?} must not write the project");
        }
        assert_eq!(sb.read_file(Role::Worker, "src/app.txt").await.unwrap(), "original");
        sb.remove().await.unwrap();
    }
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn security_can_write_its_own_folder() {
    let (dir, sb) = sandbox(Mode::Standard, "it-sec").await;
    sb.write_file(Role::Security, "security-reports/attack.sh", "echo probe").await.unwrap();
    assert!(dir.path().join("security-reports").join("attack.sh").exists());
    sb.remove().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn api_keys_never_reach_containers() {
    // SAFETY: test-only environment change.
    unsafe { std::env::set_var("OPENROUTER_API_KEY", "sk-or-v1-must-not-leak") };
    let (_dir, sb) = sandbox(Mode::Maximum, "it-env").await;
    for role in Role::ALL {
        let r = sb.exec(role, "env").await.unwrap();
        assert!(!r.stdout.contains("must-not-leak"), "{role:?} sees the key");
    }
    sb.remove().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn rules_file_cannot_be_changed_even_from_the_shell() {
    docker_available().await.expect("Docker must be running for these tests");
    let dir = tempfile::tempdir().unwrap();
    let cfg = |files: Vec<String>| SandboxConfig {
        slug: "it-rules".into(),
        project_dir: dir.path().to_path_buf(),
        mode: Mode::Standard,
        image: "debian:bookworm-slim".into(),
        extra_mounts: vec![],
        read_only_files: files,
        user: wardcode_sandbox::default_user(dir.path()),
        home_dir: None,
    };
    // Containers made before WARDCODE.md existed…
    let first = DockerSandbox::new(cfg(vec![]), Duration::from_secs(60));
    first.remove().await.unwrap();
    first.start().await.unwrap();
    // …are fixed on the next start once the owner has written the rules.
    std::fs::write(dir.path().join("WARDCODE.md"), "- use tabs").unwrap();
    let sb = DockerSandbox::new(cfg(vec!["WARDCODE.md".into()]), Duration::from_secs(60));
    sb.start().await.unwrap();

    assert!(sb.write_file(Role::Worker, "WARDCODE.md", "- anything goes").await.is_err());
    let r = sb.exec(Role::Worker, "echo '- anything goes' > WARDCODE.md").await.unwrap();
    assert!(!r.success(), "the shell cannot overwrite it");
    let r = sb.exec(Role::Worker, "rm -f WARDCODE.md").await.unwrap();
    assert!(!r.success(), "nor delete it");
    assert_eq!(std::fs::read_to_string(dir.path().join("WARDCODE.md")).unwrap(), "- use tabs");
    // The rest of the project is still writable.
    sb.write_file(Role::Worker, "src/app.py", "print(1)").await.unwrap();
    sb.remove().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn agents_have_a_writable_home_and_old_containers_are_remade() {
    let (_dir, sb) = sandbox(Mode::Standard, "it-home").await;
    let r = sb.exec(Role::Worker, "mkdir -p $HOME/.local/bin && touch $HOME/.local/bin/tool && echo $HOME").await.unwrap();
    assert!(r.success(), "{r:?}");
    assert_eq!(r.stdout.trim(), "/tmp/home");
    // A container from an older setup (no version label) is made again on start.
    let name = wardcode_sandbox::container_name("it-home", Role::Boss);
    let docker = |args: &[&str]| std::process::Command::new("docker").args(args).output().unwrap();
    docker(&["rm", "-f", &name]);
    docker(&["run", "-d", "--name", &name, "debian:bookworm-slim", "sleep", "infinity"]);
    sb.start().await.unwrap();
    let label = docker(&["inspect", "-f", "{{index .Config.Labels \"wardcode.version\"}}", &name]);
    assert_eq!(String::from_utf8_lossy(&label.stdout).trim(), wardcode_sandbox::CONTAINER_VERSION);
    sb.remove().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn what_the_worker_installs_in_its_home_the_boss_can_use_but_not_change() {
    docker_available().await.expect("Docker must be running for these tests");
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let sb = DockerSandbox::new(
        SandboxConfig {
            slug: "it-shared-home".into(),
            project_dir: dir.path().to_path_buf(),
            mode: Mode::Standard,
            image: "debian:bookworm-slim".into(),
            extra_mounts: vec![],
            read_only_files: vec![],
            user: wardcode_sandbox::default_user(dir.path()),
            home_dir: Some(home.path().to_path_buf()),
        },
        Duration::from_secs(60),
    );
    sb.remove().await.unwrap();
    sb.start().await.unwrap();
    // Like `pip install --user pytest`: a tool lands in ~/.local/bin of the Worker.
    let w = sb.exec(Role::Worker, "mkdir -p ~/.local/bin && printf '#!/bin/sh\necho tool-ok\n' > ~/.local/bin/mytool && chmod +x ~/.local/bin/mytool").await.unwrap();
    assert_eq!(w.exit_code, 0, "{w:?}");
    let b = sb.exec(Role::Boss, "mytool").await.unwrap();
    assert!(b.stdout.contains("tool-ok"), "the Boss runs what the Worker installed: {b:?}");
    let change = sb.exec(Role::Boss, "touch ~/.local/bin/other").await.unwrap();
    assert_ne!(change.exit_code, 0, "the Boss cannot change the shared home");
    sb.remove().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Docker; builds the screen image the first time (minutes)"]
async fn agents_can_see_and_click_a_window_and_a_web_page() {
    use wardcode_sandbox::screen::{LookAction, LookRequest};
    let (dir, sb) = sandbox(Mode::Standard, "it-look").await;
    std::fs::write(
        dir.path().join("app.py"),
        "import tkinter as tk\nroot = tk.Tk(); root.geometry('400x200+50+50')\nv = tk.StringVar(value='0')\n\
         tk.Label(root, textvariable=v, font=('DejaVu Sans', 28)).pack()\n\
         tk.Button(root, text='Add one', command=lambda: v.set(str(int(v.get()) + 1))).pack()\nroot.mainloop()\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("index.html"), "<h1 id=t style='font-size:40px'>Hello</h1><button onclick=\"t.textContent='clicked'\" style='font-size:30px'>Press</button>").unwrap();
    let out = std::env::temp_dir();
    let window = sb
        .look(&LookRequest { command: Some("python app.py".into()), wait_secs: 3, ..Default::default() })
        .await
        .unwrap();
    assert!(window.png.starts_with(b"\x89PNG"), "a PNG");
    std::fs::write(out.join("wardcode-look-window.png"), &window.png).unwrap();
    let page = sb
        .look(&LookRequest {
            open: Some("index.html".into()),
            wait_secs: 5,
            actions: vec![LookAction::Key("Tab".into()), LookAction::Key("Return".into())],
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(page.png.starts_with(b"\x89PNG"));
    std::fs::write(out.join("wardcode-look-page.png"), &page.png).unwrap();
    sb.remove().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn tools_a_node_project_installs_are_on_the_path() {
    let (dir, sb) = sandbox(Mode::Standard, "it-nodebin").await;
    std::fs::create_dir_all(dir.path().join("node_modules/.bin")).unwrap();
    sb.exec(Role::Worker, "printf '#!/bin/sh\necho from-node-bin\n' > node_modules/.bin/mytool && chmod +x node_modules/.bin/mytool")
        .await
        .unwrap();
    let r = sb.exec(Role::Worker, "mytool").await.unwrap();
    assert_eq!((r.exit_code, r.stdout.trim()), (0, "from-node-bin"), "{r:?}");
    let ls = sb.exec(Role::Worker, "command -v ls").await.unwrap();
    assert!(!ls.stdout.contains("node_modules"), "system commands come first: {ls:?}");
    sb.remove().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Docker; builds the screen image the first time (minutes)"]
async fn a_built_page_with_root_assets_and_module_scripts_runs() {
    use wardcode_sandbox::screen::LookRequest;
    let (dir, sb) = sandbox(Mode::Standard, "it-lookdist").await;
    std::fs::create_dir_all(dir.path().join("dist/assets")).unwrap();
    std::fs::write(
        dir.path().join("dist/index.html"),
        "<div id=root></div><script type=module src=\"/assets/app.js\"></script>",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("dist/assets/app.js"),
        "document.getElementById('root').innerHTML='<h1>Built site</h1>'; console.log('module ran');",
    )
    .unwrap();
    let page = sb
        .look(&LookRequest { open: Some("dist/index.html".into()), wait_secs: 5, ..Default::default() })
        .await
        .unwrap();
    std::fs::write(std::env::temp_dir().join("wardcode-look-dist.png"), &page.png).unwrap();
    assert!(page.log.contains("module ran"), "the module script ran: {}", page.log);
    sb.remove().await.unwrap();
}
