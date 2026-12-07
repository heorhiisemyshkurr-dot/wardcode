use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use wardcode_cli::input::Editor;
use wardcode_cli::mentions::{matching_files, project_files};

#[test]
fn the_projects_files_are_listed_without_dependencies_and_build_output() {
    let dir = tempfile::tempdir().unwrap();
    for f in ["src/App.tsx", "src/components/hero.tsx", "README.md", "node_modules/react/index.js", "dist/a.js", ".git/HEAD", "x.pyc"] {
        let p = dir.path().join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "x").unwrap();
    }
    assert_eq!(project_files(dir.path()), vec!["README.md", "src/App.tsx", "src/components/hero.tsx"]);
}

#[test]
fn files_match_by_path_then_by_name_then_anywhere() {
    let files: Vec<String> = ["src/App.tsx", "src/components/hero.tsx", "hero.md", "docs/superhero.txt"].iter().map(|s| s.to_string()).collect();
    let names = |w: &str| matching_files(&files, w).map(|f| f.into_iter().cloned().collect::<Vec<_>>());
    assert_eq!(names("@src/a"), Some(vec!["src/App.tsx".to_string()]));
    assert_eq!(names("@HERO"), Some(vec!["hero.md".to_string(), "src/components/hero.tsx".to_string(), "docs/superhero.txt".to_string()]));
    assert_eq!(names("@").map(|f| f.len()), Some(4), "a bare @ offers every file");
    assert_eq!(names("hero"), None, "not a mention");
}

#[test]
fn tab_completes_the_word_under_the_cursor() {
    let press = |c| KeyEvent::new(c, KeyModifiers::NONE);
    let mut e = Editor::default();
    for c in "look at @sr and fix".chars() {
        e.handle(press(KeyCode::Char(c)));
    }
    for _ in 0.." and fix".len() {
        e.handle(press(KeyCode::Left));
    }
    assert_eq!(e.current_word(), "@sr");
    e.replace_current_word("@src/App.tsx ");
    assert_eq!(e.buffer, "look at @src/App.tsx  and fix");
    assert_eq!(e.current_word(), "");
}
