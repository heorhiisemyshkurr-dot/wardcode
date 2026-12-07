use wardcode_cli::app::masked;

#[test]
fn key_is_shown_only_as_dots() {
    let shown = masked("sk-or-v1-secret");
    assert_eq!(shown, "•".repeat(15));
    assert!(!shown.contains("sk-or"));
}

#[test]
fn empty_key_shows_nothing() {
    assert_eq!(masked(""), "");
}
