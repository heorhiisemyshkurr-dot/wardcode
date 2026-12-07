use wardcode_store::Store;

#[tokio::test]
async fn tasks_are_created_and_updated() {
    let s = Store::open_in_memory().await.unwrap();
    let p = s.create_project("demo", "/x", "standard").await.unwrap();
    let id = s.insert_task(&p, "Parser", "Parse input").await.unwrap();
    s.update_task(id, "accepted", 2).await.unwrap();
    let tasks = s.tasks(&p).await.unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].id, id);
    assert_eq!(tasks[0].title, "Parser");
    assert_eq!(tasks[0].status, "accepted");
    assert_eq!(tasks[0].rounds, 2);
}

#[tokio::test]
async fn findings_open_and_close() {
    let s = Store::open_in_memory().await.unwrap();
    let p = s.create_project("demo", "/x", "standard").await.unwrap();
    let id = s.insert_finding(&p, "XSS", "unescaped input").await.unwrap();
    s.close_finding(id, "escaped now").await.unwrap();
    let f = s.findings(&p).await.unwrap();
    assert_eq!(f[0].status, "closed");
    assert_eq!(f[0].closed_note.as_deref(), Some("escaped now"));
}

#[tokio::test]
async fn runs_record_usage_and_stop_reason() {
    let s = Store::open_in_memory().await.unwrap();
    let p = s.create_project("demo", "/x", "standard").await.unwrap();
    let run = s.start_run(&p).await.unwrap();
    s.finish_run(run, 12, 3400, 0.5, "completed").await.unwrap();
    let r = s.run(run).await.unwrap().unwrap();
    assert_eq!(r.requests, 12);
    assert_eq!(r.tokens, 3400);
    assert!((r.cost - 0.5).abs() < 1e-9);
    assert_eq!(r.stop_reason.as_deref(), Some("completed"));
}

#[tokio::test]
async fn runs_of_a_project_are_listed_in_order() {
    let s = Store::open_in_memory().await.unwrap();
    let p = s.create_project("demo", "/x", "standard").await.unwrap();
    let other = s.create_project("other", "/y", "standard").await.unwrap();
    let a = s.start_run(&p).await.unwrap();
    s.finish_run(a, 3, 100, 0.0, "stopped").await.unwrap();
    s.start_run(&other).await.unwrap();
    let b = s.start_run(&p).await.unwrap();
    let runs = s.runs(&p).await.unwrap();
    assert_eq!(runs.iter().map(|r| r.id).collect::<Vec<_>>(), [a, b]);
    assert_eq!(runs[0].tokens, 100);
    assert_eq!(runs[1].stop_reason, None, "a run in progress has no stop reason yet");
}

#[tokio::test]
async fn all_runs_cover_every_project() {
    let s = Store::open_in_memory().await.unwrap();
    let p = s.create_project("demo", "/x", "standard").await.unwrap();
    let other = s.create_project("other", "/y", "standard").await.unwrap();
    let a = s.start_run(&p).await.unwrap();
    let b = s.start_run(&other).await.unwrap();
    assert_eq!(s.all_runs().await.unwrap().iter().map(|r| r.id).collect::<Vec<_>>(), [a, b]);
}

#[tokio::test]
async fn notes_are_kept_per_project_and_can_be_deleted() {
    let s = Store::open_in_memory().await.unwrap();
    let p = s.create_project("demo", "/x", "standard").await.unwrap();
    let other = s.create_project("other", "/y", "standard").await.unwrap();
    let a = s.add_note(&p, "architecture", "calc.py holds the logic").await.unwrap();
    let b = s.add_note(&p, "mistake", "pytest needs __init__.py").await.unwrap();
    s.add_note(&other, "decision", "elsewhere").await.unwrap();
    let notes = s.notes(&p).await.unwrap();
    assert_eq!(notes.iter().map(|n| (n.id, n.kind.as_str())).collect::<Vec<_>>(), [(a, "architecture"), (b, "mistake")]);
    assert!(!s.delete_note(&other, a).await.unwrap(), "a note of another project is not deleted");
    assert!(s.delete_note(&p, a).await.unwrap());
    assert_eq!(s.notes(&p).await.unwrap().len(), 1);
    assert!(!s.delete_note(&p, a).await.unwrap(), "already gone");
}

#[tokio::test]
async fn tasks_are_hard_unless_marked_easy() {
    let s = Store::open_in_memory().await.unwrap();
    let p = s.create_project("demo", "/x", "standard").await.unwrap();
    let a = s.insert_task(&p, "Parser", "d").await.unwrap();
    let b = s.insert_task(&p, "Readme", "d").await.unwrap();
    s.set_task_hard(b, false).await.unwrap();
    let t = s.tasks(&p).await.unwrap();
    assert_eq!((t[0].id, t[0].hard), (a, true));
    assert_eq!((t[1].id, t[1].hard), (b, false));
}

#[tokio::test]
async fn task_times_are_kept() {
    let s = Store::open_in_memory().await.unwrap();
    let p = s.create_project("demo", "/x", "standard").await.unwrap();
    let id = s.insert_task(&p, "Parser", "d").await.unwrap();
    assert_eq!((s.tasks(&p).await.unwrap()[0].started_at, s.tasks(&p).await.unwrap()[0].finished_at), (None, None));
    s.mark_task_started(id).await.unwrap();
    let first = s.tasks(&p).await.unwrap()[0].started_at.unwrap();
    s.mark_task_started(id).await.unwrap();
    assert_eq!(s.tasks(&p).await.unwrap()[0].started_at, Some(first), "only the first start counts");
    s.mark_task_finished(id).await.unwrap();
    assert!(s.tasks(&p).await.unwrap()[0].finished_at.unwrap() >= first);
}
