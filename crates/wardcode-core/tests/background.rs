use wardcode_core::background::{BG_DIR, parse_status, start_script, status_script, stop_script};

#[test]
fn a_background_command_runs_in_its_own_group_with_its_output_in_a_log() {
    let s = start_script(2, "npm run dev -- --host 'x'");
    assert!(s.contains("cd /workspace"), "{s}");
    assert!(s.contains(r#"setsid sh -c 'npm run dev -- --host '\''x'\'''"#), "quoted: {s}");
    assert!(s.contains(&format!("> {BG_DIR}/2.log 2>&1 < /dev/null &")), "all streams to the log: {s}");
    assert!(s.contains(&format!("echo $! > {BG_DIR}/2.pid")), "{s}");
    assert!(stop_script(2).contains("kill -TERM -\"$P\""), "the whole group stops");
    assert!(status_script(2).contains(&format!("{BG_DIR}/2.log")));
}

#[test]
fn the_status_says_whether_it_runs_and_what_it_printed() {
    assert_eq!(parse_status("WARD-BG-STATE running\nVITE ready\n  Local: http://localhost:5173/\n"), (true, "VITE ready\n  Local: http://localhost:5173/".to_string()));
    assert_eq!(parse_status("WARD-BG-STATE ended\nError: port in use"), (false, "Error: port in use".to_string()));
    assert_eq!(parse_status("WARD-BG-STATE ended\n"), (false, String::new()));
}
