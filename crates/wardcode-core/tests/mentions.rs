use wardcode_core::mentioned_files;

#[test]
fn files_named_with_at_are_found() {
    assert_eq!(
        mentioned_files("look at @src/App.tsx, and @README.md! also @src/App.tsx"),
        vec!["src/App.tsx".to_string(), "README.md".to_string()]
    );
    assert_eq!(mentioned_files(r"see @.\src\lib.rs"), vec!["src/lib.rs".to_string()]);
}

#[test]
fn people_mails_and_paths_outside_the_project_are_not_files() {
    assert!(mentioned_files("@Boss please, mail me at me@x.com").is_empty());
    assert!(mentioned_files("@../secret.txt @/etc/passwd").is_empty());
}
