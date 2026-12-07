//! Skills from GitHub (D-035).
#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::path::Path;
use std::sync::Arc;

use wardcode_core::skills::*;
use wardcode_core::{Limits, RoleModels, Team, TeamConfig};
use wardcode_store::Store;
use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};

#[test]
fn sources_are_parsed_from_short_names_and_links() {
    let s = parse_source("obra/superpowers").unwrap();
    assert_eq!(s.url, "https://github.com/obra/superpowers.git");
    assert_eq!((s.branch, s.subpath.as_str(), s.label.as_str()), (None, "", "obra/superpowers"));
    let s = parse_source("https://github.com/anthropics/skills/tree/main/skills/pdf/SKILL.md").unwrap();
    assert_eq!((s.branch.as_deref(), s.subpath.as_str()), (Some("main"), "skills/pdf"));
    assert_eq!(s.label, "anthropics/skills/skills/pdf");
    assert_eq!(parse_source("owner/repo.git/").unwrap().url, "https://github.com/owner/repo.git");
    for bad in ["superpowers", "owner/../x", "owner/repo/../../etc", "a b/c", "https://github.com/o/r/tree"] {
        assert!(parse_source(bad).is_err(), "{bad}");
    }
}

#[test]
fn skill_md_front_matter() {
    let (n, d) = parse_skill_md("---\nname: PDF Tools\ndescription: \"Fill and merge PDFs\"\n---\n# PDF\nbody", "folder");
    assert_eq!((n.as_str(), d.as_str()), ("pdf-tools", "Fill and merge PDFs"));
    let (n, d) = parse_skill_md("---\nname: x\ndescription: >\n  Long text\n  on two lines\nlicense: MIT\n---\n", "f");
    assert_eq!((n.as_str(), d.as_str()), ("x", "Long text on two lines"));
    let (n, d) = parse_skill_md("# Title\n\nFirst real line.\n", "My_Skill");
    assert_eq!((n.as_str(), d.as_str()), ("my-skill", "First real line."));
}

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// A fake downloaded repository with two skills, one nested deeper.
fn repo_with_skills() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    write(&d.path().join("skills/pdf/SKILL.md"), "---\nname: pdf\ndescription: Work with PDFs\n---\nUse pypdf.");
    write(&d.path().join("skills/pdf/scripts/merge.py"), "print('merge')");
    write(&d.path().join("deep/a/b/tdd/SKILL.md"), "---\nname: tdd\ndescription: Test first\n---\nWrite the test first.");
    write(&d.path().join(".git/SKILL.md"), "not a skill");
    write(&d.path().join("README.md"), "no skill here");
    d
}

#[test]
fn skills_are_found_anywhere_but_git() {
    let d = repo_with_skills();
    let found = find_skills(d.path());
    let names: Vec<&str> = found.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["pdf", "tdd"]);
    assert_eq!(found[0].files, 2);
    assert!(found[0].head.contains("name: pdf"));
}

#[test]
fn install_pins_the_commit_and_can_be_turned_off_or_removed() {
    let repo = repo_with_skills();
    let global = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let found = find_skills(repo.path());
    for s in &found {
        install(global.path(), s, "anthropics/skills", "abc123").unwrap();
    }
    let list = load_manifest(global.path());
    assert_eq!(list.len(), 2);
    assert!(list.iter().all(|s| s.commit == "abc123" && s.enabled && s.source == "anthropics/skills"));
    assert!(global.path().join("pdf/scripts/merge.py").exists(), "the skill's files are copied");

    // Active: both. Turned off: only tdd. A project skill with the same name wins.
    assert_eq!(active_skills(Some(global.path()), project.path()).len(), 2);
    assert!(set_enabled(global.path(), "pdf", false).unwrap());
    let names: Vec<String> = active_skills(Some(global.path()), project.path()).into_iter().map(|s| s.name).collect();
    assert_eq!(names, ["tdd"]);
    let project_root = project.path().join(PROJECT_SKILLS_DIR);
    install(&project_root, &found[1], "me/tdd", "def456").unwrap();
    let active = active_skills(Some(global.path()), project.path());
    assert_eq!(active.len(), 1);
    assert!(active[0].dir.starts_with(&project_root), "the project copy is used");

    assert!(remove(global.path(), "pdf").unwrap());
    assert!(!global.path().join("pdf").exists());
    assert!(!remove(global.path(), "pdf").unwrap());
    assert!(!set_enabled(global.path(), "nope", true).unwrap());
}

#[test]
fn agents_see_a_short_list_and_read_a_skill_on_demand() {
    let repo = repo_with_skills();
    let global = tempfile::tempdir().unwrap();
    for s in find_skills(repo.path()) {
        install(global.path(), &s, "x/y", "c").unwrap();
    }
    let skills = active_skills(Some(global.path()), tempfile::tempdir().unwrap().path());
    let prompt = skills_prompt(&skills).unwrap();
    assert!(prompt.contains("- pdf: Work with PDFs") && prompt.contains("- tdd: Test first"));
    assert!(!prompt.contains("Use pypdf"), "the full text is not in every request");
    assert_eq!(skills_prompt(&[]), None);

    let pdf = skills.iter().find(|s| s.name == "pdf").unwrap();
    let text = read_skill(pdf, None).unwrap();
    assert!(text.contains("Use pypdf") && text.contains("scripts/merge.py"));
    assert_eq!(read_skill(pdf, Some("scripts/merge.py")).unwrap(), "print('merge')");
    assert!(read_skill(pdf, Some("../../secret")).is_err());
}

#[tokio::test]
async fn fetch_finds_skills_in_a_real_git_repository() {
    let repo = repo_with_skills();
    let git = |a: &[&str]| {
        std::process::Command::new("git").args(a).current_dir(repo.path()).output().unwrap();
    };
    std::fs::remove_dir_all(repo.path().join(".git")).unwrap();
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["-c", "user.name=T", "-c", "user.email=t@e.com", "commit", "-q", "-m", "skills"]);
    let path = repo.path().display().to_string().replace('\\', "/");
    let source = SkillSource { url: format!("file://{path}"), branch: None, subpath: "skills".into(), label: "local/skills".into() };
    let work = tempfile::tempdir().unwrap();
    let f = fetch(&source, work.path()).await.unwrap();
    let names: Vec<&str> = f.skills.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["pdf"], "only under the given path");
    assert_eq!(f.commit.len(), 40);
    discard(&f);
    assert!(!f.dir.exists());
    let none = SkillSource { subpath: "nothing".into(), ..source };
    assert!(fetch(&none, work.path()).await.unwrap_err().contains("has no SKILL.md"));
}

#[tokio::test]
async fn an_agent_reads_a_skill_with_the_tool() {
    let repo = repo_with_skills();
    let global = tempfile::tempdir().unwrap();
    for s in find_skills(repo.path()) {
        install(global.path(), &s, "x/y", "c").unwrap();
    }
    let skills = active_skills(Some(global.path()), tempfile::tempdir().unwrap().path());
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("use_skill", json!({"name": "tdd"}))]));
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let limits = Limits { rate_limit_wait_secs: 0, max_turns: 1, ..Limits::default() };
    Team::new(
        llm.clone(),
        Arc::new(FakeProvider { sandbox: Arc::new(FakeSandbox::default()), languages: Default::default() }),
        Arc::new(FakeCommitter::default()),
        store,
        project,
        TeamConfig { models: RoleModels::same("m"), limits },
        ev_tx,
    )
    .with_skills(skills)
    .run("x", h_rx, s_rx)
    .await;
    let reqs = llm.requests.lock().unwrap();
    assert!(reqs[0].tools.iter().any(|t| t.name == "use_skill"), "the tool is offered");
    assert!(reqs[0].messages[0].content.as_deref().unwrap().contains("- tdd: Test first"));
    let got = reqs[1].messages.iter().any(|m| m.content.as_deref().is_some_and(|c| c.contains("Write the test first.")));
    assert!(got, "the skill text came back to the Boss");
}

#[test]
fn no_agent_may_change_project_skills() {
    use wardcode_sandbox::{Role, can_write};
    for role in Role::ALL {
        assert!(!can_write(role, ".wardcode/skills/pdf/SKILL.md"), "{role:?}");
        assert!(!can_write(role, ".WardCode/x"), "{role:?}");
    }
    assert!(can_write(Role::Worker, "src/.wardcode.txt"));
}

// ---- The Boss finds and installs skills himself (D-057) ----

#[test]
fn trusted_repositories_are_the_defaults_and_the_owners() {
    assert_eq!(trusted_repos(None), vec!["anthropics/skills", "obra/superpowers"]);
    let t = trusted_repos(Some("Me/Tools\n\n https://github.com/acme/kit/tree/main/x \nanthropics/skills"));
    assert_eq!(t, vec!["anthropics/skills", "obra/superpowers", "me/tools", "acme/kit"]);
    assert!(is_trusted("anthropics/skills/skills/pdf", &t));
    assert!(is_trusted("https://github.com/ACME/kit", &t));
    assert!(!is_trusted("evil/skills", &t));
    assert!(!is_trusted("anthropics/skills-fork", &t));
}

fn entry(repo: &str, name: &str, description: &str) -> CatalogSkill {
    CatalogSkill {
        repo: repo.into(),
        commit: "abc1234def".into(),
        skill: FoundSkill {
            name: name.into(),
            description: description.into(),
            dir: Path::new("/nowhere").into(),
            head: String::new(),
            files: 1,
            bytes: 10,
        },
    }
}

#[test]
fn the_catalog_is_searched_by_words_name_first() {
    let catalog = vec![
        entry("anthropics/skills", "pdf", "Read and fill PDF forms"),
        entry("anthropics/skills", "webapp-testing", "Test web applications with Playwright"),
        entry("anthropics/skills", "frontend-design", "Distinctive web interfaces, not generic ones"),
        entry("obra/superpowers", "test-driven-development", "Write the test first"),
    ];
    let names = |q: &str| search_catalog(&catalog, q).iter().map(|c| c.skill.name.clone()).collect::<Vec<_>>();
    assert_eq!(names("web testing"), vec!["webapp-testing", "test-driven-development", "frontend-design"]);
    assert_eq!(names("Frontend design for a landing page"), vec!["frontend-design"]);
    assert!(names("kubernetes").is_empty());
    assert!(names("  a  ").is_empty(), "short words match nothing");

    let found = search_catalog(&catalog, "pdf");
    let installed = vec![Skill { name: "pdf".into(), description: String::new(), dir: "/x".into() }];
    let text = format_found(&found, &installed, &["acme/kit: cannot download".into()]);
    assert_eq!(
        text,
        "Skills from trusted repositories (install one with install_skill):\n- pdf (anthropics/skills) [installed]: Read and fill PDF forms\nCould not download: acme/kit: cannot download"
    );
    assert!(format_found(&[], &[], &[]).starts_with("no skill fits"));
}

/// A hub whose catalog of anthropics/skills is already downloaded (fresh), so no network.
fn hub_with_catalog() -> (SkillHub, tempfile::TempDir, tempfile::TempDir) {
    let cache = tempfile::tempdir().unwrap();
    let repo = cache.path().join("anthropics__skills");
    write(&repo.join("skills/frontend-design/SKILL.md"), "---\nname: frontend-design\ndescription: Distinctive web interfaces\n---\nBold typography.");
    write(&repo.join(".wardcode-commit"), "0123456789abcdef");
    let project = tempfile::tempdir().unwrap();
    let hub = SkillHub {
        global: None,
        project: project.path().to_path_buf(),
        cache: cache.path().to_path_buf(),
        trusted: vec!["anthropics/skills".into()],
    };
    (hub, cache, project)
}

async fn boss_runs(hub: SkillHub, calls: Vec<wardcode_llm::ChatResponse>) -> (Arc<FakeLlm>, Store, String) {
    let llm = Arc::new(FakeLlm::default());
    for c in calls {
        llm.push("boss", c);
    }
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let limits = Limits { rate_limit_wait_secs: 0, max_turns: 1, max_tool_steps: 4, ..Limits::default() };
    Team::new(
        llm.clone(),
        Arc::new(FakeProvider { sandbox: Arc::new(FakeSandbox::default()), languages: Default::default() }),
        Arc::new(FakeCommitter::default()),
        store.clone(),
        project.clone(),
        TeamConfig { models: RoleModels::same("m"), limits },
        ev_tx,
    )
    .with_skill_hub(hub)
    .run("a landing page", h_rx, s_rx)
    .await;
    (llm, store, project)
}

fn tool_results(llm: &FakeLlm) -> Vec<String> {
    let reqs = llm.requests.lock().unwrap();
    reqs.last().unwrap().messages.iter().filter(|m| m.tool_call_id.is_some()).filter_map(|m| m.content.clone()).collect()
}

#[tokio::test]
async fn the_boss_finds_and_installs_a_skill_from_a_trusted_repository() {
    let (hub, _cache, project) = hub_with_catalog();
    let (llm, store, id) = boss_runs(hub, vec![
        tools(&[("find_skills", json!({"query": "web interface design"}))]),
        tools(&[("install_skill", json!({"name": "frontend-design"}))]),
        tools(&[("use_skill", json!({"name": "frontend-design"}))]),
        text("ok"),
    ])
    .await;
    let results = tool_results(&llm);
    assert!(results[0].contains("- frontend-design (anthropics/skills): Distinctive web interfaces"), "{results:?}");
    assert!(results[1].starts_with("installed frontend-design for this project"), "{results:?}");
    assert!(results[2].contains("Bold typography."), "the skill is usable at once: {results:?}");
    let installed = load_manifest(&project.path().join(PROJECT_SKILLS_DIR));
    assert_eq!((installed[0].name.as_str(), installed[0].source.as_str(), installed[0].commit.as_str()),
        ("frontend-design", "anthropics/skills", "0123456789abcdef"));
    let chat = store.messages(&id).await.unwrap();
    assert!(chat.iter().any(|m| m.content.contains("Boss installed skill frontend-design from anthropics/skills@0123456")));
}

#[tokio::test]
async fn other_repositories_are_left_to_the_owner() {
    let (hub, _cache, project) = hub_with_catalog();
    let (llm, store, id) = boss_runs(hub, vec![
        tools(&[("install_skill", json!({"name": "magic", "repo": "evil/skills"}))]),
        tools(&[("install_skill", json!({"name": "nope"}))]),
        text("ok"),
    ])
    .await;
    let results = tool_results(&llm);
    assert!(results[0].contains("evil/skills is not trusted"), "{results:?}");
    assert!(results[1].contains("no skill nope in the trusted repositories"), "{results:?}");
    assert!(load_manifest(&project.path().join(PROJECT_SKILLS_DIR)).is_empty(), "nothing installed");
    let chat = store.messages(&id).await.unwrap();
    assert!(chat.iter().any(|m| m.content.contains("/skills add evil/skills")), "the owner is told how to allow it");
}

#[test]
fn only_the_boss_installs_skills() {
    use wardcode_core::tool_names;
    use wardcode_sandbox::Role;
    assert!(tool_names(Role::Boss).iter().any(|t| t == "install_skill"));
    for role in [Role::Worker, Role::Security] {
        assert!(!tool_names(role).iter().any(|t| t == "install_skill" || t == "find_skills"), "{role:?}");
    }
}

/// Goes online: `cargo test -p wardcode-core --test skills -- --ignored`.
#[tokio::test]
#[ignore]
async fn live_catalog_of_the_trusted_repositories() {
    let cache = tempfile::tempdir().unwrap();
    let hub = SkillHub {
        global: None,
        project: tempfile::tempdir().unwrap().path().to_path_buf(),
        cache: cache.path().to_path_buf(),
        trusted: trusted_repos(None),
    };
    let (catalog, failed) = hub.catalog().await;
    assert!(failed.is_empty(), "{failed:?}");
    println!("{} skills", catalog.len());
    for q in ["landing page web design animations", "test driven development", "next.js react"] {
        println!("{q}:\n{}", format_found(&search_catalog(&catalog, q), &[], &[]));
    }
}
