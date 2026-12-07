use wardcode_cli::publish::{PushTarget, chrono_like::Stamp, pr_body, pr_branch, push, push_target};

#[test]
fn push_takes_nothing_new_or_an_address() {
    assert_eq!(push_target(""), Ok(PushTarget::Connected));
    assert_eq!(push_target(" new "), Ok(PushTarget::New));
    assert_eq!(push_target("https://github.com/a/b.git"), Ok(PushTarget::Url("https://github.com/a/b.git".into())));
    assert!(push_target("--force").is_err());
    assert!(push_target("my repo").is_err());
}

#[test]
fn a_pull_request_lists_the_accepted_tasks() {
    let body = pr_body(&[(1, "Hero".into()), (3, "Install tabs".into())]);
    assert!(body.contains("- #1 Hero\n- #3 Install tabs"), "{body}");
    assert!(body.contains("WardCode"));
    assert!(pr_body(&[]).contains("No accepted tasks"));
}

#[test]
fn branch_names_carry_the_time() {
    assert_eq!(pr_branch(Stamp(0)), "wardcode/19700101-000000");
    assert_eq!(pr_branch(Stamp(1_700_000_000)), "wardcode/20231114-221320");
    assert_eq!(pr_branch(Stamp(951_782_400)), "wardcode/20000229-000000", "a leap day");
}

#[tokio::test]
async fn push_without_a_repository_says_how_to_connect_one() {
    wardcode_cli::i18n::set_lang(wardcode_cli::i18n::Lang::En);
    let dir = tempfile::tempdir().unwrap();
    std::process::Command::new("git").args(["init", "-q"]).current_dir(dir.path()).output().unwrap();
    let err = push(dir.path(), "x <x@y>", PushTarget::Connected, "demo").await.unwrap_err();
    assert!(err.contains("/push new") && err.contains("/push <address>"), "{err}");
}
