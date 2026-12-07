//! "The test must fail without the code" (D-043).
#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::sync::Arc;

use wardcode_core::verify::{READY_MARK, WorkChange, is_test_file, split_changes, without_code_script};
use wardcode_core::{Limits, Report, RoleModels, StopReason, Team, TeamConfig};
use wardcode_store::Store;
use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};

fn change(path: &str, before: Option<&str>) -> WorkChange {
    WorkChange { path: path.into(), before: before.map(String::from) }
}

#[test]
fn test_files_are_recognised() {
    for t in ["tests/test_calc.py", "test_calc.py", "calc_test.go", "src/calc.test.ts", "web/app.spec.js", "src/__tests__/a.js", "spec/a_spec.rb"] {
        assert!(is_test_file(t), "{t}");
    }
    for c in ["calc.py", "src/contest.py", "latest.py", "notes.md"] {
        assert!(!is_test_file(c), "{c}");
    }
}

#[test]
fn changes_split_into_tests_and_code_without_infrastructure() {
    let all = [
        change("calc.py", None),
        change("tests/test_calc.py", None),
        change("security-reports/attack.py", None),
        change(".wardcode/skills/x/SKILL.md", None),
        change("WARDCODE.md", Some("x")),
        change("README.md", Some("x")),
        change("docs/guide.html", None),
    ];
    let (tests, code) = split_changes(&all);
    assert_eq!(tests.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), ["tests/test_calc.py"]);
    assert_eq!(code.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), ["calc.py"]);
}

#[test]
fn the_script_removes_new_code_restores_old_code_and_runs_the_tests() {
    let new = change("calc.py", None);
    let old = change("src/it's.py", Some("print('old')\n"));
    let s = without_code_script(&[&new, &old], "python -m pytest -q").unwrap();
    assert!(s.starts_with("set -e; rm -rf /tmp/ward-check; mkdir -p /tmp/ward-check; cp -a /workspace/. /tmp/ward-check/; cd /tmp/ward-check"));
    assert!(s.contains("rm -f -- 'calc.py'"));
    assert!(s.contains("mkdir -p -- 'src'; printf '%s' 'cHJpbnQoJ29sZCcpCg==' | base64 -d > 'src/it'\\''s.py'"), "{s}");
    assert!(s.ends_with(&format!("echo {READY_MARK}; set +e; python -m pytest -q")));
    let huge = change("big.py", Some(&"x".repeat(200_000)));
    assert!(without_code_script(&[&huge], "t").is_none(), "too big to send in one command");
}

async fn accept_with(changes: Option<Vec<WorkChange>>, tests_pass_without_code: bool) -> (Report, Arc<FakeSandbox>) {
    accept_with_files(changes, tests_pass_without_code, &[]).await
}

/// `files` are what the project holds now, as the sandbox sees it after the task.
async fn accept_with_files(
    changes: Option<Vec<WorkChange>>,
    tests_pass_without_code: bool,
    files: &[(&str, &str)],
) -> (Report, Arc<FakeSandbox>) {
    accept_with_run(changes, tests_pass_without_code, files, None, &[]).await
}

/// `run`: the run command the Worker sets (D-085). `silent`: commands the sandbox runs
/// without printing anything, which is how a program with no entry point behaves.
async fn accept_with_run(
    changes: Option<Vec<WorkChange>>,
    tests_pass_without_code: bool,
    files: &[(&str, &str)],
    run: Option<&str>,
    silent: &[&str],
) -> (Report, Arc<FakeSandbox>) {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "Calc", "description": "d"}]}))]));
    llm.push("boss", tools(&[]));
    // Both in one turn: the turn count is what the fake script is built around.
    match run {
        Some(c) => llm.push(
            "worker",
            tools(&[
                ("set_test_command", json!({"command": "python -m pytest -q"})),
                ("set_run_command", json!({"command": c})),
            ]),
        ),
        None => llm.push("worker", tools(&[("set_test_command", json!({"command": "python -m pytest -q"}))])),
    }
    llm.push("worker", tools(&[("submit_task", json!({"task_id": 1}))]));
    llm.push("security", text("Nothing found."));
    llm.push("boss", tools(&[("approve_test_command", json!({}))]));
    llm.push("boss", tools(&[("accept_task", json!({"task_id": 1}))]));
    let sandbox = Arc::new(FakeSandbox::default());
    for (path, text) in files {
        sandbox.files.lock().unwrap().insert(path.to_string(), text.to_string());
    }
    if !tests_pass_without_code {
        sandbox.fail_containing.lock().unwrap().push("WARD-CHECK-READY".into());
    }
    sandbox.silent_containing.lock().unwrap().extend(silent.iter().map(|s| s.to_string()));
    let committer = Arc::new(FakeCommitter::default());
    *committer.changes.lock().unwrap() = changes;
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let report = Team::new(
        llm,
        Arc::new(FakeProvider { sandbox: sandbox.clone(), languages: Default::default() }),
        committer,
        store,
        project,
        TeamConfig { models: RoleModels::same("m"), limits: Limits { rate_limit_wait_secs: 0, max_turns: 8, ..Limits::default() } },
        ev_tx,
    )
    .run("calc", h_rx, s_rx)
    .await;
    (report, sandbox)
}

fn accepted(r: &Report) -> bool {
    r.tasks.iter().all(|t| t.status == "accepted")
}

#[tokio::test]
async fn a_test_that_fails_without_the_code_lets_the_task_through() {
    let (r, sandbox) = accept_with(Some(vec![change("calc.py", None), change("tests/test_calc.py", None)]), false).await;
    assert_eq!(r.reason, StopReason::Completed);
    assert!(accepted(&r));
    let cmds = sandbox.commands.lock().unwrap();
    assert!(cmds.iter().any(|(_, c)| c.contains("rm -f -- 'calc.py'") && c.ends_with("python -m pytest -q")), "the check ran");
}

#[tokio::test]
async fn a_test_that_passes_without_the_code_is_refused() {
    let (r, _) = accept_with(Some(vec![change("calc.py", None), change("tests/test_calc.py", None)]), true).await;
    assert!(!accepted(&r), "{r:?}");
}

#[tokio::test]
async fn code_without_a_test_is_refused() {
    let (r, sandbox) = accept_with(Some(vec![change("calc.py", None)]), false).await;
    assert!(!accepted(&r));
    assert!(!sandbox.commands.lock().unwrap().iter().any(|(_, c)| c.contains("WARD-CHECK-READY")), "no copy needed to see it");
}

#[tokio::test]
async fn unknown_changes_or_test_only_tasks_skip_the_check() {
    let (r, _) = accept_with(None, true).await;
    assert!(accepted(&r), "a committer that cannot tell skips the check");
    // Only tests and documentation changed: nothing to take out, so nothing to check.
    let (r, sandbox) = accept_with(Some(vec![change("tests/test_more.py", None), change("README.md", Some("x"))]), true).await;
    assert!(accepted(&r), "{r:?}");
    assert!(!sandbox.commands.lock().unwrap().iter().any(|(_, c)| c.contains("WARD-CHECK-READY")));
}

#[test]
fn the_copy_check_imports_the_copy_not_the_workspace() {

    let c = WorkChange { path: "calc.py".into(), before: None };
    let s = without_code_script(&[&c], "pytest -q").unwrap();
    assert!(s.contains("export PYTHONPATH=/tmp/ward-check"), "{s}");
}

#[test]
fn files_tools_write_by_themselves_are_neither_code_nor_tests() {
    use wardcode_core::verify::is_generated;
    for p in ["__pycache__/calculator.cpython-312.pyc", "__pycache__/test_calculator.cpython-312-pytest-9.2.0.pyc",
              ".pytest_cache/v/cache/nodeids", "calc.egg-info/PKG-INFO", "node_modules/x/index.js", "pkg/mod.pyc"] {
        assert!(is_generated(p), "{p}");
    }
    for p in ["calculator.py", "tests/test_calculator.py", "src/cache.py"] {
        assert!(!is_generated(p), "{p}");
    }
    let changes = [change("__pycache__/test_calculator.cpython-312.pyc", Some("x")), change("calculator.py", Some("y"))];
    let (tests, code) = split_changes(&changes);
    assert!(tests.is_empty(), "a .pyc is not a locked test");
    assert_eq!(code.len(), 1);
}

#[test]
fn a_locked_test_file_may_grow_but_not_change() {
    use wardcode_core::verify::only_added;
    let old = "def test_add():\n    assert add(1, 2) == 3\n";
    assert!(only_added(old, &format!("{old}\ndef test_sub():\n    assert sub(3, 1) == 2\n")), "a new test at the end");
    assert!(only_added(old, &format!("import pytest\n\n{old}")), "a line before");
    assert!(!only_added(old, "def test_add():\n    assert add(1, 2) == 4\n"), "an assertion changed");
    assert!(!only_added(old, "def test_sub():\n    assert sub(3, 1) == 2\n"), "the old test deleted");
    assert!(only_added("a\n\nb\n", "a\nb  \n"), "blank lines and trailing spaces do not count");
}

#[test]
fn only_the_container_root_itself_counts_as_the_container_path() {
    use wardcode_core::verify::container_path_line;
    for line in ["subprocess.run([\"python\", \"/workspace/main.py\"])", "cd /workspace", "PATH=/workspace:$PATH", "open('/workspace')"] {
        assert!(container_path_line("tests/test_main.py", line).is_some(), "{line}");
    }
    // A folder that only ends in the same letters, and relative paths, are fine.
    for line in ["from pkg.workspaces import a", "run('./workspace/main.py')", "open('workspace/main.py')", "\"workspaces\": [\"packages/*\"]"] {
        assert!(container_path_line("tests/test_main.py", line).is_none(), "{line}");
    }
    // The line number and the line itself come back, so the message can point at it.
    let text = "import os\n\nPATH = \"/workspace/main.py\"\n";
    assert_eq!(container_path_line("main.py", text), Some((3, "PATH = \"/workspace/main.py\"".to_string())));
    // A file that describes a container may name it.
    assert!(container_path_line("Dockerfile", "WORKDIR /workspace").is_none());
    assert!(container_path_line(".devcontainer/devcontainer.json", "\"workspaceFolder\": \"/workspace\"").is_none());
}

#[tokio::test]
async fn a_task_that_writes_the_container_path_into_the_project_is_refused() {
    // Exactly what the live end-to-end run delivered: tests that run /workspace/main.py.
    let delivered = "import subprocess\n\ndef test_repl():\n    subprocess.run([\"python\", \"/workspace/main.py\"])\n";
    let (r, sandbox) = accept_with_files(
        Some(vec![change("main.py", None), change("tests/test_main.py", None)]),
        false,
        &[("main.py", "print(1)\n"), ("tests/test_main.py", delivered)],
    )
    .await;
    assert!(!accepted(&r), "it passes in the container and breaks for the customer: {r:?}");
    // Refused before the suite was even run: the path alone decides it.
    assert!(
        !sandbox.commands.lock().unwrap().iter().any(|(_, c)| c.contains("WARD-CHECK-READY")),
        "no need to run anything to see the path"
    );
}

#[tokio::test]
async fn the_same_project_with_relative_paths_is_accepted() {
    let fixed = "import subprocess\n\ndef test_repl():\n    subprocess.run([\"python\", \"main.py\"])\n";
    let (r, _) = accept_with_files(
        Some(vec![change("main.py", None), change("tests/test_main.py", None)]),
        false,
        &[("main.py", "print(1)\n"), ("tests/test_main.py", fixed)],
    )
    .await;
    assert!(accepted(&r), "{r:?}");
}

#[test]
fn a_python_program_that_defines_main_and_never_calls_it_is_unstartable() {
    use wardcode_core::verify::unstartable_program;
    // The delivered file, shortened: this is what `python console.py` printed — nothing.
    let delivered = "from calculator import calculate\n\ndef main() -> None:\n    while True:\n        print(input())\n";
    assert!(unstartable_program("console.py", delivered));

    // With the guard it starts, however it is written.
    for end in ["if __name__ == \"__main__\":\n    main()\n", "if __name__ == '__main__':\n    main()\n"] {
        assert!(!unstartable_program("console.py", &format!("{delivered}\n{end}")), "{end}");
    }

    // A library is not a program: nothing here is called main.
    assert!(!unstartable_program("calculator.py", "def calculate(a, op, b):\n    return a + b\n"));
    // Files that are never started by hand, and tests, are left alone.
    assert!(!unstartable_program("pkg/__init__.py", delivered));
    assert!(!unstartable_program("setup.py", delivered));
    assert!(!unstartable_program("tests/test_console.py", delivered));
    // Not Python: this rule knows nothing about other languages.
    assert!(!unstartable_program("main.go", "func main() {}\n"));
    // An indented `def main` is a method on something, not the entry point.
    assert!(!unstartable_program("app.py", "class App:\n    def main(self):\n        pass\n"));
}

#[tokio::test]
async fn a_program_that_cannot_be_started_is_refused() {
    // The run that delivered this was accepted: 2/2 tasks, 61 tests passing, and
    // `python console.py` printed nothing and exited 0.
    let delivered = "from calculator import calculate\n\ndef main() -> None:\n    print(calculate(1, '+', 2))\n";
    let (r, sandbox) = accept_with_files(
        Some(vec![change("console.py", None), change("tests/test_console.py", None)]),
        false,
        &[("console.py", delivered), ("tests/test_console.py", "from console import main\n\ndef test_main():\n    main()\n")],
    )
    .await;
    assert!(!accepted(&r), "the tests pass and the program does not run: {r:?}");
    assert!(
        !sandbox.commands.lock().unwrap().iter().any(|(_, c)| c.contains("WARD-CHECK-READY")),
        "reading the file is enough to see it"
    );
}

#[tokio::test]
async fn the_same_program_with_an_entry_point_is_accepted() {
    let fixed = "from calculator import calculate\n\ndef main() -> None:\n    print(calculate(1, '+', 2))\n\n\nif __name__ == \"__main__\":\n    main()\n";
    let (r, sandbox) = accept_with_run(
        Some(vec![change("console.py", None), change("tests/test_console.py", None)]),
        false,
        &[("console.py", fixed), ("tests/test_console.py", "from console import main\n\ndef test_main():\n    main()\n")],
        Some("python console.py"),
        &[],
    )
    .await;
    assert!(accepted(&r), "{r:?}");
    // And it was really started, not just declared (D-085).
    assert!(
        sandbox.commands.lock().unwrap().iter().any(|(_, c)| c.contains("python console.py")),
        "acceptance starts the program itself"
    );
}

#[tokio::test]
async fn a_program_the_customer_starts_is_not_submitted_without_a_command_that_starts_it() {
    let fixed = "def main() -> None:\n    print(1)\n\n\nif __name__ == \"__main__\":\n    main()\n";
    let (r, _) = accept_with_files(
        Some(vec![change("console.py", None), change("tests/test_console.py", None)]),
        false,
        &[("console.py", fixed), ("tests/test_console.py", "from console import main\n\ndef test_main():\n    main()\n")],
    )
    .await;
    assert!(!accepted(&r), "nobody could have seen it run: {r:?}");
}

#[tokio::test]
async fn a_program_that_starts_and_prints_nothing_is_refused() {
    // The tests pass, the file has its guard, the command is right — and starting it
    // produces not one byte. Exactly what `python console.py` did in run bydv0u96y.
    let fixed = "def main() -> None:\n    print(1)\n\n\nif __name__ == \"__main__\":\n    main()\n";
    let (r, _) = accept_with_run(
        Some(vec![change("console.py", None), change("tests/test_console.py", None)]),
        false,
        &[("console.py", fixed), ("tests/test_console.py", "from console import main\n\ndef test_main():\n    main()\n")],
        Some("python console.py"),
        &["python console.py"],
    )
    .await;
    assert!(!accepted(&r), "a program that prints nothing is not finished work: {r:?}");
}

#[test]
fn an_entry_point_is_only_claimed_where_it_is_certain() {
    use wardcode_core::verify::has_entry_point;
    assert!(has_entry_point("console.py", "def main():\n    pass\n\nif __name__ == \"__main__\":\n    main()\n"));
    assert!(has_entry_point("src/main.rs", "fn main() {\n}\n"));
    assert!(has_entry_point("cmd/app/main.go", "package main\n\nfunc main() {\n}\n"));
    assert!(has_entry_point("package.json", "{\n  \"scripts\": {\"start\": \"node index.js\"}\n}\n"));

    // A library has nothing to start, and must not be asked for a run command.
    assert!(!has_entry_point("calculator.py", "def calculate(a, b):\n    return a + b\n"));
    assert!(!has_entry_point("src/lib.rs", "pub fn add(a: u8) -> u8 { a }\n"));
    assert!(!has_entry_point("package.json", "{\n  \"name\": \"calc\"\n}\n"));
    // Tests run themselves, and infrastructure is not the project.
    assert!(!has_entry_point("tests/test_main.py", "if __name__ == \"__main__\":\n    main()\n"));
    assert!(!has_entry_point("security-reports/attack.py", "if __name__ == \"__main__\":\n    go()\n"));
    // Nothing recognized: no demand is made.
    assert!(!has_entry_point("index.html", "<html></html>"));
}

#[test]
fn starting_the_program_asks_only_that_it_print_something() {
    use wardcode_core::verify::startup_problem;
    // It ran: anything on stdout is enough, whatever the exit code.
    assert_eq!(startup_problem("2 + 2 = 4\n", "", 0, false), None);
    assert_eq!(startup_problem("> ", "Traceback (most recent call last)\nEOFError\n", 1, false), None);
    // Output only on stderr, and not a crash: usage text, a log line, a complaint about
    // missing arguments. All of that is a program that started.
    assert_eq!(startup_problem("", "usage: calc [-h] a op b\n", 2, false), None);

    // The two shapes of a program that did not start.
    assert!(startup_problem("", "", 0, false).is_some(), "silent exit 0: no entry point");
    assert!(startup_problem("", "", 1, false).is_some(), "silent failure");
    assert!(startup_problem("", "ModuleNotFoundError: No module named 'calc'\n", 1, false).is_some());
    assert!(startup_problem("", "", -1, true).is_some(), "printed nothing and hung");
    assert!(startup_problem("", "", 124, false).is_some(), "killed by timeout");
    // Crashed before printing, but it did print: that is a running program's own error.
    assert_eq!(startup_problem("starting\n", "ModuleNotFoundError\n", 1, false), None);
}

#[tokio::test]
async fn the_checks_read_every_changed_file_at_once_not_one_at_a_time() {
    // Eight changed files, each read costing 200 ms, as a container round-trip does
    // (measured here: about 445 ms). Read one after another the acceptance checks
    // alone would spend seconds on nothing but waiting, and the scanners run after
    // every single Worker turn.
    let files: Vec<String> = (0..8).map(|i| format!("src/m{i}.py")).collect();
    let on_disk: Vec<(&str, &str)> = files.iter().map(|f| (f.as_str(), "x = 1\n")).collect();
    let changes: Vec<WorkChange> = files
        .iter()
        .map(|f| change(f, None))
        .chain(std::iter::once(change("tests/test_all.py", None)))
        .collect();

    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "T", "description": "d"}]}))]));
    llm.push("boss", tools(&[]));
    llm.push("worker", tools(&[("set_test_command", json!({"command": "python -m pytest -q"}))]));
    llm.push("worker", tools(&[("submit_task", json!({"task_id": 1}))]));
    llm.push("security", text("Nothing found."));
    llm.push("boss", tools(&[("approve_test_command", json!({}))]));
    llm.push("boss", tools(&[("accept_task", json!({"task_id": 1}))]));
    let sandbox = Arc::new(FakeSandbox::default());
    for (path, text) in &on_disk {
        sandbox.files.lock().unwrap().insert((*path).to_string(), (*text).to_string());
    }
    sandbox.files.lock().unwrap().insert("tests/test_all.py".into(), "def test_x():\n    assert True\n".into());
    *sandbox.read_delay_ms.lock().unwrap() = 200;
    sandbox.fail_containing.lock().unwrap().push("WARD-CHECK-READY".into());
    let committer = Arc::new(FakeCommitter::default());
    *committer.changes.lock().unwrap() = Some(changes);
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);

    let started = std::time::Instant::now();
    let report = Team::new(
        llm,
        Arc::new(FakeProvider { sandbox, languages: Default::default() }),
        committer,
        store,
        project,
        TeamConfig { models: RoleModels::same("m"), limits: Limits { rate_limit_wait_secs: 0, max_turns: 8, ..Limits::default() } },
        ev_tx,
    )
    .run("calc", h_rx, s_rx)
    .await;
    let took = started.elapsed();

    assert!(accepted(&report), "{report:?}");
    // Read one file at a time, the scanner pass and the two acceptance checks would
    // need well over three seconds of pure waiting; together they need a fraction.
    assert!(took < std::time::Duration::from_secs(3), "the checks read the files one by one: {took:?}");
}
