use wardcode_cli::browser::{OPENROUTER_KEYS_URL, open_command};

#[test]
fn key_page_is_openrouter() {
    assert_eq!(OPENROUTER_KEYS_URL, "https://openrouter.ai/keys");
}

#[test]
fn open_command_passes_the_url_last() {
    let (program, args) = open_command(OPENROUTER_KEYS_URL);
    assert!(!program.is_empty());
    assert_eq!(args.last().map(String::as_str), Some(OPENROUTER_KEYS_URL));
    if cfg!(windows) {
        assert_eq!(program, "cmd");
        assert_eq!(args[..3], ["/C", "start", ""], "empty title so the URL is not taken as the title");
    }
}

#[test]
fn every_provider_has_a_key_page_to_open() {
    for p in wardcode_llm::providers::PROVIDERS {
        assert!(p.keys_url.starts_with("https://"), "{}", p.id);
        let (_, args) = open_command(p.keys_url);
        assert_eq!(args.last().map(String::as_str), Some(p.keys_url));
    }
}
