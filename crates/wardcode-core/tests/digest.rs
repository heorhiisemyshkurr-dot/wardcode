use wardcode_core::earlier_digest;

#[test]
fn the_customer_and_the_decisions_are_kept_the_rest_left_out() {
    let entries = [
        ("human", "Make a site: dark theme, install tabs, copy button"),
        ("boss", "→ create_tasks({\"tasks\":[]}) ⇒ planned 3 tasks"),
        ("worker", "→ read_file({\"path\":\"a.ts\"}) ⇒ lots of code"),
        ("worker", "I will now write the code."),
        ("boss", "→ reject_task({\"task_id\":2,\"reason\":\"no copy button\"}) ⇒ returned"),
        ("system", "No snapshot before this Worker turn"),
    ];
    let d = earlier_digest(&entries, 8_000);
    assert!(d.contains("[human]: Make a site: dark theme, install tabs, copy button"), "{d}");
    assert!(d.contains("[boss]: create_tasks(") && d.contains("no copy button"), "{d}");
    assert!(!d.contains("read_file") && !d.contains("I will now") && !d.contains("snapshot"), "{d}");
}

#[test]
fn over_the_limit_the_oldest_calls_go_and_the_customer_stays() {
    let call = format!("→ accept_task({{\"task_id\":1}}) ⇒ {}", "x".repeat(300));
    let mut entries = vec![("human", "first request")];
    for _ in 0..30 {
        entries.push(("boss", call.as_str()));
    }
    entries.push(("human", "second request"));
    let d = earlier_digest(&entries, 2_000);
    assert!(d.len() <= 2_100, "{}", d.len());
    assert!(d.contains("first request") && d.contains("second request"), "{d}");
    assert!(d.contains("accept_task"), "the newest calls stay while they fit");
}

#[test]
fn nothing_important_says_so() {
    assert_eq!(earlier_digest(&[("worker", "→ list_files({}) ⇒ a")], 100), "(nothing important)");
}
