use std::path::PathBuf;

use wardcode_sandbox::{
    ExtraMount, Mode, Role, SandboxConfig, all_container_names, can_write, container_name, exec_args,
    image_for_language, network_name, run_args, stop_args, validate_rel_path,
};

fn cfg(mode: Mode) -> SandboxConfig {
    SandboxConfig {
        slug: "demo".into(),
        project_dir: PathBuf::from("/home/u/demo"),
        mode,
        image: "node:22".into(),
        extra_mounts: vec![],
        read_only_files: vec![],
        user: "1000:1000".into(),
        home_dir: None,
    }
}

fn joined(args: &[String]) -> String {
    args.join(" ")
}

#[test]
fn container_and_network_names_are_per_project() {
    assert_eq!(container_name("demo", Role::Worker), "wardcode-demo-worker");
    assert_eq!(container_name("demo", Role::Boss), "wardcode-demo-boss");
    assert_eq!(container_name("demo", Role::Security), "wardcode-demo-security");
    assert_eq!(network_name("demo"), "wardcode-demo-net");
}

/// D-089. The end of a run stops the containers and does not remove them: removing
/// them is the user's command (P-13), and `/resume` needs the same container back with
/// the pytest and the node_modules the run installed in it.
#[test]
fn a_finished_run_stops_every_container_of_the_project_and_removes_none() {
    let names = all_container_names("demo");
    assert_eq!(
        names,
        ["wardcode-demo-boss", "wardcode-demo-worker", "wardcode-demo-security", "wardcode-demo-screen"],
        "the screen container is one of them: a `look` leaves it running too"
    );
    for name in &names {
        let a = stop_args(name);
        assert_eq!(a[0], "stop", "stop, never rm: {a:?}");
        assert!(!a.contains(&"-f".to_string()) && !a.contains(&"rm".to_string()), "{a:?}");
        assert_eq!(a.last().unwrap(), name);
        // `sleep infinity` does not leave on SIGTERM, so the grace is spent on
        // nothing: measured 1.5 s a container with one second, 3.6 s with the default.
        let grace: u32 = a[a.iter().position(|x| x == "--time").expect("a short wait") + 1].parse().unwrap();
        assert!(grace <= 2, "{a:?}");
    }
    assert!(!stop_args("wardcode-demo-boss").contains(&network_name("demo")), "the network is left alone");
}

#[test]
fn worker_mounts_project_read_write() {
    let a = joined(&run_args(&cfg(Mode::Standard), Role::Worker));
    assert!(a.contains("type=bind,source=/home/u/demo,target=/workspace"));
    assert!(!a.contains("target=/workspace,readonly"));
}

#[test]
fn boss_mounts_project_read_only() {
    let a = joined(&run_args(&cfg(Mode::Standard), Role::Boss));
    assert!(a.contains("type=bind,source=/home/u/demo,target=/workspace,readonly"));
    assert!(!a.contains("target=/workspace/security"));
}

#[test]
fn security_mounts_project_read_only_and_security_dir_writable() {
    let a = joined(&run_args(&cfg(Mode::Standard), Role::Security));
    assert!(a.contains("target=/workspace,readonly"));
    let sec = PathBuf::from("/home/u/demo").join("security-reports");
    assert!(a.contains(&format!("type=bind,source={},target=/workspace/security", sec.display())));
    assert!(!a.contains("target=/workspace/security,readonly"));
}

#[test]
fn standard_mode_runs_without_root_and_without_shared_network() {
    let args = run_args(&cfg(Mode::Standard), Role::Worker);
    let a = joined(&args);
    assert!(a.contains("--user 1000:1000"));
    assert!(!a.contains("wardcode-demo-net"));
}

#[test]
fn maximum_mode_runs_as_root_on_shared_network() {
    let a = joined(&run_args(&cfg(Mode::Maximum), Role::Security));
    assert!(!a.contains("--user"));
    assert!(a.contains("--network wardcode-demo-net"));
}

#[test]
fn extra_mounts_only_in_maximum_mode() {
    let mut c = cfg(Mode::Standard);
    c.extra_mounts = vec![ExtraMount { host: PathBuf::from("/data"), target: "/extra/data".into(), read_only: true }];
    assert!(!joined(&run_args(&c, Role::Worker)).contains("/extra/data"));
    c.mode = Mode::Maximum;
    assert!(joined(&run_args(&c, Role::Worker)).contains("type=bind,source=/data,target=/extra/data,readonly"));
}

/// No key and no variable of the user's computer may reach a container: the only
/// variables are a fixed list with fixed values (paths inside the container). `-e NAME`
/// without a value would copy the host's variable, so it is never used.
#[test]
fn containers_get_only_fixed_variables_never_the_hosts() {
    const ALLOWED: [&str; 5] = ["HOME", "PYTHONUSERBASE", "NPM_CONFIG_PREFIX", "PATH", "PYTHONPATH"];
    for mode in [Mode::Standard, Mode::Maximum] {
        for role in [Role::Boss, Role::Worker, Role::Security] {
            let args = run_args(&cfg(mode), role);
            assert!(!args.iter().any(|a| a.starts_with("--env")), "{role:?} {mode:?}: no --env / --env-file");
            for (i, a) in args.iter().enumerate() {
                if a == "-e" {
                    let value = &args[i + 1];
                    let (name, v) = value.split_once('=').unwrap_or_else(|| panic!("{value}: copies a host variable"));
                    assert!(ALLOWED.contains(&name), "{role:?} {mode:?}: {name} is not allowed");
                    assert!(v.starts_with('/'), "{name}={v}: only container paths");
                    assert!(!v.to_lowercase().contains("key") && !v.contains("sk-"), "{name}={v}");
                }
            }
        }
    }
}

#[test]
fn run_keeps_container_alive_and_labels_it() {
    let a = joined(&run_args(&cfg(Mode::Standard), Role::Worker));
    assert!(a.starts_with("run -d --name wardcode-demo-worker"));
    assert!(a.contains("--label wardcode.project=demo"));
    assert!(a.ends_with("node:22 sleep infinity"));
}

#[test]
fn exec_runs_shell_in_workspace() {
    let args = exec_args("wardcode-demo-worker", "npm test");
    assert_eq!(
        args,
        vec![
            "exec", "-w", "/workspace", "wardcode-demo-worker", "sh", "-c",
            "PATH=\"$PATH:/workspace/node_modules/.bin\"; export PATH; npm test",
        ]
    );
}

#[test]
fn relative_paths_are_normalized() {
    assert_eq!(validate_rel_path("src/main.rs").unwrap(), "src/main.rs");
    assert_eq!(validate_rel_path("./src\\lib.rs").unwrap(), "src/lib.rs");
}

#[test]
fn unsafe_paths_are_rejected() {
    for p in ["", "/etc/passwd", "../x", "a/../../b", "C:\\x", "a/./../.."] {
        assert!(validate_rel_path(p).is_err(), "{p} must be rejected");
    }
}

#[test]
fn write_permissions_follow_roles() {
    assert!(can_write(Role::Worker, "src/main.rs"));
    assert!(!can_write(Role::Boss, "notes.md"));
    assert!(can_write(Role::Security, "security-reports/attack.sh"));
    assert!(!can_write(Role::Security, "src/main.rs"));
    assert!(!can_write(Role::Security, "securityx/a.sh"));
}

#[test]
fn image_is_chosen_by_language() {
    assert_eq!(image_for_language("node"), "node:22");
    assert_eq!(image_for_language("JavaScript"), "node:22");
    assert_eq!(image_for_language("python"), "python:3.12");
    assert_eq!(image_for_language("rust"), "rust:1");
    assert_eq!(image_for_language("go"), "golang:1");
    assert_eq!(image_for_language("cobol"), "node:22", "unknown languages get Node and Python");
    assert_eq!(image_for_language("other"), "node:22");
    assert_eq!(image_for_language("html"), "node:22");
}

#[test]
fn standard_mode_runs_as_the_configured_user() {
    let mut c = cfg(Mode::Standard);
    c.user = "501:20".into();
    assert!(joined(&run_args(&c, Role::Worker)).contains("--user 501:20"));
}

#[test]
fn default_user_is_project_owner_or_1000() {
    let dir = tempfile::tempdir().unwrap();
    let u = wardcode_sandbox::default_user(dir.path());
    assert!(u.contains(':'));
    #[cfg(not(unix))]
    assert_eq!(u, "1000:1000");
}
#[test]
fn rules_file_is_mounted_read_only_for_the_worker() {
    let mut c = cfg(Mode::Standard);
    c.read_only_files = vec![wardcode_sandbox::RULES_FILE.into()];
    let w = joined(&run_args(&c, Role::Worker));
    assert!(w.contains("target=/workspace/WARDCODE.md,readonly"), "{w}");
    // The rest of the project stays writable for the Worker.
    assert!(w.contains("target=/workspace "), "{w}");
    // Boss and Security see the whole project read-only anyway.
    assert!(!joined(&run_args(&c, Role::Boss)).contains("WARDCODE.md"));
}

#[test]
fn no_agent_may_write_the_rules_file() {
    for role in Role::ALL {
        assert!(!can_write(role, "WARDCODE.md"), "{role:?}");
        assert!(!can_write(role, "wardcode.md"), "{role:?}: case does not matter");
    }
    assert!(can_write(Role::Worker, "docs/WARDCODE.md"), "only the file in the project root is the rules file");
}

#[test]
fn standard_mode_gives_agents_a_writable_home_for_pip_and_npm() {
    let a = run_args(&cfg(Mode::Standard), Role::Worker);
    let j = joined(&a);
    assert!(j.contains("-e HOME=/tmp/home"), "{j}");
    assert!(j.contains("-e PYTHONUSERBASE=/tmp/home/.local"), "{j}");
    let path = a.iter().find(|x| x.starts_with("PATH=")).unwrap();
    assert!(path.starts_with("PATH=/tmp/home/.local/bin:") && path.contains(":/usr/bin:"), "{path}");
    // Root (Maximum mode) has its own writable home.
    assert!(!joined(&run_args(&cfg(Mode::Maximum), Role::Worker)).contains("HOME="));
}

#[test]
fn containers_carry_the_setup_version() {
    let j = joined(&run_args(&cfg(Mode::Standard), Role::Boss));
    assert!(j.contains(&format!("wardcode.version={}", wardcode_sandbox::CONTAINER_VERSION)), "{j}");
}

#[test]
fn a_full_workspace_path_means_the_path_in_the_project() {
    // Seen live: the Worker read "/workspace/calc.py" and was refused.
    assert_eq!(validate_rel_path("/workspace/calc.py").unwrap(), "calc.py");
    assert_eq!(validate_rel_path("/workspace/src/a.py").unwrap(), "src/a.py");
    assert!(validate_rel_path("/workspace/../etc/passwd").is_err());
    assert!(validate_rel_path("/etc/passwd").is_err());
    assert!(validate_rel_path("/workspace").is_err());
}

#[test]
fn the_project_folder_is_importable_for_python_in_every_mode() {
    for mode in [Mode::Standard, Mode::Maximum] {
        assert!(joined(&run_args(&cfg(mode), Role::Worker)).contains("-e PYTHONPATH=/workspace"), "{mode:?}");
    }
}

#[test]
fn the_shared_home_is_writable_only_for_the_worker() {
    let mut c = cfg(Mode::Standard);
    c.home_dir = Some(PathBuf::from("/data/wardcode/homes/demo"));
    let worker = joined(&run_args(&c, Role::Worker));
    assert!(worker.contains("type=bind,source=/data/wardcode/homes/demo,target=/tmp/home ") || worker.ends_with("target=/tmp/home"), "{worker}");
    for role in [Role::Boss, Role::Security] {
        assert!(joined(&run_args(&c, role)).contains("source=/data/wardcode/homes/demo,target=/tmp/home,readonly"), "{role:?}");
    }
    c.mode = Mode::Maximum;
    assert!(!joined(&run_args(&c, Role::Worker)).contains("/data/wardcode/homes"), "Maximum mode keeps root's own home");
}

#[test]
fn a_python_project_gets_pytest_before_the_first_turn() {
    use wardcode_sandbox::bootstrap_command;
    assert!(bootstrap_command("python").unwrap().contains("pip install --user"));
    assert!(bootstrap_command("Python").unwrap().contains("pytest"));
    assert_eq!(bootstrap_command("node"), None);
    assert_eq!(bootstrap_command("rust"), None);
}

#[test]
fn the_screen_container_is_a_read_only_boss_with_the_screen_image() {
    use wardcode_sandbox::screen::{SCREEN_IMAGE, screen_run_args};
    let a = screen_run_args(&cfg(Mode::Standard));
    let j = joined(&a);
    assert!(j.contains("--name wardcode-demo-screen") && j.contains("wardcode.role=screen"), "{j}");
    assert!(j.contains("target=/workspace,readonly"), "the screen only reads the project: {j}");
    assert!(a.contains(&SCREEN_IMAGE.to_string()));
    assert!(!j.contains("wardcode-demo-boss"));
}

#[test]
fn a_look_script_starts_the_app_does_the_actions_and_takes_a_screenshot() {
    use wardcode_sandbox::screen::{LookAction, LookRequest, look_script};
    let s = look_script(&LookRequest {
        command: Some("python app.py".into()),
        actions: vec![LookAction::Click { x: 249, y: 116 }, LookAction::Type("it's 2+3".into()), LookAction::Key("Return".into()), LookAction::Wait(99)],
        wait_secs: 3,
        ..Default::default()
    })
    .unwrap();
    assert!(s.contains("setsid sh -c 'python app.py'"), "{s}");
    assert!(s.contains("xdotool mousemove 249 116 click 1"));
    assert!(s.contains(r"xdotool type --delay 60 -- 'it'\''s 2+3'"), "quoted: {s}");
    assert!(s.contains("xdotool key -- 'Return'"));
    assert!(s.contains("sleep 30\n"), "waits are capped");
    assert!(s.contains("import -window root"));
    assert!(!s.contains("pkill -f"), "a pkill -f would kill this very script");
    let page = look_script(&LookRequest { open: Some("/workspace/web/index.html".into()), ..Default::default() }).unwrap();
    assert!(page.contains("--app=http://127.0.0.1:8765/index.html"), "served, not opened as a file: {page}");
    assert!(page.contains("python3 -m http.server 8765 --bind 127.0.0.1 --directory '/workspace/web'"), "{page}");
    assert!(!page.contains("file://"), "{page}");
    let root = look_script(&LookRequest { open: Some("index.html".into()), ..Default::default() }).unwrap();
    assert!(root.contains("--directory '/workspace' ") && root.contains("8765/index.html"), "{root}");
    assert!(page.contains("--enable-logging=stderr") && page.contains("grep -a 'CONSOLE'"), "a page reports its console: {page}");
    assert!(!s.contains("grep -a 'CONSOLE'"), "a window app reports its own output");
    assert!(look_script(&LookRequest { open: Some("../etc/passwd".into()), ..Default::default() }).is_err());
    assert!(look_script(&LookRequest::default()).is_err(), "nothing to look at");
}

#[test]
fn the_screenshot_and_the_app_output_are_read_back() {
    use wardcode_sandbox::screen::{decode_base64, parse_look_output};
    assert_eq!(decode_base64("iVBORw==").unwrap(), b"\x89PNG");
    assert_eq!(decode_base64("aGk=").unwrap(), b"hi");
    assert_eq!(decode_base64("bad"), None);
    let shot = parse_look_output("noise\nWARDCODE-SHOT-BEGIN\niVBORw==\nWARDCODE-SHOT-END\nWARDCODE-LOG-BEGIN\nTraceback: boom\n", "").unwrap();
    assert_eq!(shot.png, b"\x89PNG");
    assert_eq!(shot.log, "Traceback: boom");
    assert!(parse_look_output("", "import: unable to open X server").unwrap_err().to_string().contains("unable to open X server"));
}
