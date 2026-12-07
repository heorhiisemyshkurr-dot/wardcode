use wardcode_store::{ProjectState, Store};

#[tokio::test]
async fn new_project_has_empty_state() {
    let s = Store::open_in_memory().await.unwrap();
    let p = s.create_project("demo", "/x", "standard").await.unwrap();
    assert_eq!(
        s.project_state(&p).await.unwrap(),
        ProjectState { language: None, test_command: None, test_approved: false, run_command: None }
    );
}

#[tokio::test]
async fn language_and_test_command_are_saved() {
    let s = Store::open_in_memory().await.unwrap();
    let p = s.create_project("demo", "/x", "standard").await.unwrap();
    s.set_project_language(&p, "node").await.unwrap();
    s.set_project_test(&p, Some("npm test"), true).await.unwrap();
    // D-085: how the customer starts it is saved too, so a resumed session still
    // checks that the program runs.
    s.set_project_run(&p, Some("npm start")).await.unwrap();
    assert_eq!(
        s.project_state(&p).await.unwrap(),
        ProjectState {
            language: Some("node".into()),
            test_command: Some("npm test".into()),
            test_approved: true,
            run_command: Some("npm start".into()),
        }
    );
}

#[tokio::test]
async fn sessions_show_idea_and_progress_newest_first() {
    let s = Store::open_in_memory().await.unwrap();
    let a = s.create_project("calc", "/work/calc", "standard").await.unwrap();
    s.add_message(&a, "human", "text", "Build a calculator").await.unwrap();
    s.add_message(&a, "human", "text", "Add tests too").await.unwrap();
    let t1 = s.insert_task(&a, "Parser", "").await.unwrap();
    s.insert_task(&a, "CLI", "").await.unwrap();
    s.update_task(t1, "accepted", 0).await.unwrap();
    let b = s.create_project("calc", "/work/calc", "standard").await.unwrap();
    let c = s.create_project("todo", "/work/todo", "standard").await.unwrap();

    let here = s.sessions(Some("/work/calc")).await.unwrap();
    assert_eq!(here.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), [b.as_str(), a.as_str()]);
    let first = &here[1];
    assert_eq!(first.idea, "Build a calculator");
    assert_eq!(first.path, "/work/calc");
    assert_eq!((first.tasks_done, first.tasks_total), (1, 2));
    assert_eq!(here[0].idea, "");

    let all = s.sessions(None).await.unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].id, c);
}

#[tokio::test]
async fn project_mode_is_returned_for_resume() {
    let s = Store::open_in_memory().await.unwrap();
    let p = s.create_project("demo", "/x", "maximum").await.unwrap();
    let info = s.sessions(None).await.unwrap().remove(0);
    assert_eq!(info.id, p);
    assert_eq!(info.mode, "maximum");
    assert_eq!(info.name, "demo");
}

#[tokio::test]
async fn a_session_is_called_by_the_bosss_name_once_given() {
    let s = Store::open_in_memory().await.unwrap();
    let p = s.create_project("calc", "/work/calc", "standard").await.unwrap();
    assert_eq!(s.sessions(None).await.unwrap()[0].label(), "calc", "the folder before anything else");
    s.add_message(&p, "human", "text", "Make a site where people can install WardCode, with animations").await.unwrap();
    assert!(s.sessions(None).await.unwrap()[0].label().starts_with("Make a site"), "then the first request");
    s.set_project_title_once(&p, "WardCode landing").await.unwrap();
    s.set_project_title_once(&p, "Something else").await.unwrap();
    let info = s.sessions(None).await.unwrap().remove(0);
    assert_eq!((info.title.as_str(), info.label()), ("WardCode landing", "WardCode landing"), "named once, never renamed");
}
