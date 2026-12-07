//! Skills from GitHub (D-035): folders with a `SKILL.md` (Agent Skills format: front
//! matter with `name` and `description`, then instructions). Installed for all
//! projects or for one, pinned to a commit. Agents see only the list; the full text
//! comes with the `use_skill` tool when a skill fits the task.

use std::path::{Path, PathBuf};

use wardcode_llm::ToolDef;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::team::cut_middle;

pub const SKILL_FILE: &str = "SKILL.md";
/// List of installed skills in a skills folder.
pub const MANIFEST: &str = "skills.json";
/// Skills of one project, inside the project folder (read-only for agents).
pub const PROJECT_SKILLS_DIR: &str = ".wardcode/skills";
/// Files bigger than this are not copied from a skill.
const MAX_FILE_BYTES: u64 = 512 * 1024;
/// A skill bigger than this is refused.
const MAX_SKILL_BYTES: u64 = 2 * 1024 * 1024;
/// How deep a repository is searched for `SKILL.md`.
const MAX_DEPTH: usize = 6;
/// Characters of a skill file one `use_skill` call returns.
pub const SKILL_TEXT_LIMIT: usize = 12_000;
/// Skills listed in each request, and the length of each description there.
pub const SKILLS_IN_PROMPT: usize = 30;
const DESCRIPTION_IN_PROMPT: usize = 200;
/// Lines of `SKILL.md` shown to the owner before installing.
const HEAD_LINES: usize = 15;

/// Where to download skills from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillSource {
    pub url: String,
    pub branch: Option<String>,
    /// Folder inside the repository to search, "" for all of it.
    pub subpath: String,
    /// `owner/repo[/path]`, shown to the user and saved with the skill.
    pub label: String,
}

fn safe_segment(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

/// Parse `owner/repo`, `owner/repo/path/to/skill`, or a GitHub URL
/// (`https://github.com/owner/repo[/tree/branch/path]`).
pub fn parse_source(spec: &str) -> Result<SkillSource, String> {
    let bad =
        || format!("expected owner/repo or owner/repo/path (a GitHub repository), got \"{spec}\"");
    let s = spec.trim().trim_end_matches('/');
    let s = s
        .strip_prefix("https://github.com/")
        .or_else(|| s.strip_prefix("http://github.com/"))
        .or_else(|| s.strip_prefix("github.com/"))
        .unwrap_or(s);
    let parts: Vec<&str> = s.split('/').collect();
    if parts.len() < 2 {
        return Err(bad());
    }
    let owner = parts[0];
    let repo = parts[1].trim_end_matches(".git");
    if !safe_segment(owner) || !safe_segment(repo) {
        return Err(bad());
    }
    let (branch, rest) = match parts.get(2) {
        Some(&"tree") | Some(&"blob") => match parts.get(3) {
            Some(b) if safe_segment(b) => (Some(b.to_string()), &parts[4.min(parts.len())..]),
            _ => return Err(bad()),
        },
        _ => (None, &parts[2..]),
    };
    if !rest.iter().all(|p| safe_segment(p)) {
        return Err(bad());
    }
    // A link to the SKILL.md itself means its folder.
    let rest: Vec<&str> = rest.iter().copied().filter(|p| *p != SKILL_FILE).collect();
    let subpath = rest.join("/");
    let label = if subpath.is_empty() {
        format!("{owner}/{repo}")
    } else {
        format!("{owner}/{repo}/{subpath}")
    };
    Ok(SkillSource {
        url: format!("https://github.com/{owner}/{repo}.git"),
        branch,
        subpath,
        label,
    })
}

/// A skill name as the Agent Skills format allows: lower-case letters, digits and dashes.
pub fn skill_name(raw: &str) -> Option<String> {
    let mut s = String::new();
    for c in raw.trim().chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c.to_ascii_lowercase());
        } else if !s.ends_with('-') && !s.is_empty() {
            s.push('-');
        }
    }
    let s: String = s.trim_matches('-').chars().take(64).collect();
    let s = s.trim_end_matches('-').to_string();
    (!s.is_empty()).then_some(s)
}

/// Name and description from `SKILL.md`. Without front matter: the folder name and
/// the first line of text.
pub fn parse_skill_md(text: &str, folder: &str) -> (String, String) {
    let text = text.trim_start_matches('\u{feff}');
    let mut name = None;
    let mut description = None;
    let mut body = text;
    if let Some(rest) = text.strip_prefix("---")
        && let Some(end) = rest.find("\n---")
    {
        let front = &rest[..end];
        body = &rest[end + 4..];
        let lines: Vec<&str> = front.lines().collect();
        let mut i = 0;
        while i < lines.len() {
            let line = lines[i];
            if let Some((k, v)) = line.split_once(':')
                && !line.starts_with(' ')
            {
                let mut value = v.trim().to_string();
                // Folded or literal block (`>` / `|`): the indented lines below.
                if value == ">" || value == "|" || value == ">-" || value == "|-" {
                    let mut parts = vec![];
                    while i + 1 < lines.len() && (lines[i + 1].starts_with(' ') || lines[i + 1].trim().is_empty()) {
                        i += 1;
                        parts.push(lines[i].trim());
                    }
                    value = parts.join(" ").trim().to_string();
                }
                let value = value.trim_matches('"').trim_matches('\'').to_string();
                match k.trim() {
                    "name" => name = Some(value),
                    "description" => description = Some(value),
                    _ => {}
                }
            }
            i += 1;
        }
    }
    let name = name
        .and_then(|n| skill_name(&n))
        .or_else(|| skill_name(folder))
        .unwrap_or_else(|| "skill".into());
    let description = description.filter(|d| !d.is_empty()).unwrap_or_else(|| {
        body.lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('#'))
            .unwrap_or("")
            .to_string()
    });
    (name, description)
}

/// A skill found in a downloaded repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundSkill {
    pub name: String,
    pub description: String,
    pub dir: PathBuf,
    /// The first lines of `SKILL.md`, shown before installing.
    pub head: String,
    pub files: usize,
    pub bytes: u64,
}

/// Every folder under `root` that holds a `SKILL.md` (not looking inside a skill).
pub fn find_skills(root: &Path) -> Vec<FoundSkill> {
    let mut found = Vec::new();
    walk(root, 0, &mut found);
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

fn walk(dir: &Path, depth: usize, found: &mut Vec<FoundSkill>) {
    let skill_md = dir.join(SKILL_FILE);
    if skill_md.is_file() {
        let text = std::fs::read_to_string(&skill_md).unwrap_or_default();
        let folder = dir
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_default();
        let (name, description) = parse_skill_md(&text, &folder);
        let head = text.lines().take(HEAD_LINES).collect::<Vec<_>>().join("\n");
        let (files, bytes) = size_of(dir);
        found.push(FoundSkill {
            name,
            description,
            dir: dir.to_path_buf(),
            head,
            files,
            bytes,
        });
        return;
    }
    if depth >= MAX_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| e.file_name() != ".git")
        .map(|e| e.path())
        .collect();
    dirs.sort();
    for d in dirs {
        walk(&d, depth + 1, found);
    }
}

fn size_of(dir: &Path) -> (usize, u64) {
    let mut files = 0;
    let mut bytes = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() && e.file_name() != ".git" {
                stack.push(e.path());
            } else if t.is_file() {
                files += 1;
                bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    (files, bytes)
}

/// A downloaded repository waiting for the owner's decision.
#[derive(Debug, Clone)]
pub struct Fetched {
    pub source: SkillSource,
    pub commit: String,
    pub skills: Vec<FoundSkill>,
    /// The temporary clone; delete it with [`discard`] after installing or cancelling.
    pub dir: PathBuf,
}

/// Download `source` into a new folder under `work` and find its skills.
pub async fn fetch(source: &SkillSource, work: &Path) -> Result<Fetched, String> {
    std::fs::create_dir_all(work).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = work.join(format!(".download-{stamp}"));
    let commit =
        match wardcode_git::clone_shallow(&source.url, source.branch.as_deref(), &dir).await {
            Ok(c) => c,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(format!("cannot download {}: {e}", source.label));
            }
        };
    let search = if source.subpath.is_empty() {
        dir.clone()
    } else {
        dir.join(&source.subpath)
    };
    let skills = if search.is_dir() {
        find_skills(&search)
    } else {
        vec![]
    };
    if skills.is_empty() {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(format!("{} has no {SKILL_FILE}", source.label));
    }
    Ok(Fetched {
        source: source.clone(),
        commit,
        skills,
        dir,
    })
}

/// Delete a downloaded repository.
pub fn discard(f: &Fetched) {
    let _ = std::fs::remove_dir_all(&f.dir);
}

/// One installed skill, as kept in `skills.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledSkill {
    pub name: String,
    pub description: String,
    /// `owner/repo[/path]`.
    pub source: String,
    /// The commit it was installed from: it never changes by itself.
    pub commit: String,
    pub enabled: bool,
}

/// Installed skills of a skills folder (none when the folder or list is missing).
pub fn load_manifest(root: &Path) -> Vec<InstalledSkill> {
    std::fs::read_to_string(root.join(MANIFEST))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_manifest(root: &Path, list: &[InstalledSkill]) -> Result<(), String> {
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(list).map_err(|e| e.to_string())?;
    std::fs::write(root.join(MANIFEST), text).map_err(|e| e.to_string())
}

/// Copy a found skill into `root/<name>` (replacing an older copy) and record it.
pub fn install(root: &Path, skill: &FoundSkill, source: &str, commit: &str) -> Result<(), String> {
    if skill.bytes > MAX_SKILL_BYTES {
        return Err(format!(
            "{} is too big ({} KB; the limit is {} KB)",
            skill.name,
            skill.bytes / 1024,
            MAX_SKILL_BYTES / 1024
        ));
    }
    let target = root.join(&skill.name);
    let _ = std::fs::remove_dir_all(&target);
    copy_dir(&skill.dir, &target)?;
    let mut list = load_manifest(root);
    list.retain(|s| s.name != skill.name);
    list.push(InstalledSkill {
        name: skill.name.clone(),
        description: skill.description.clone(),
        source: source.to_string(),
        commit: commit.to_string(),
        enabled: true,
    });
    list.sort_by(|a, b| a.name.cmp(&b.name));
    save_manifest(root, &list)
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for e in std::fs::read_dir(from)
        .map_err(|e| e.to_string())?
        .flatten()
    {
        let Ok(t) = e.file_type() else { continue };
        let name = e.file_name();
        if t.is_dir() && name != ".git" {
            copy_dir(&e.path(), &to.join(&name))?;
        } else if t.is_file() && e.metadata().map(|m| m.len()).unwrap_or(0) <= MAX_FILE_BYTES {
            std::fs::copy(e.path(), to.join(&name)).map_err(|e| e.to_string())?;
        }
        // Links and very big files are skipped.
    }
    Ok(())
}

/// Remove a skill. `false` when it is not installed there.
pub fn remove(root: &Path, name: &str) -> Result<bool, String> {
    let mut list = load_manifest(root);
    let before = list.len();
    list.retain(|s| s.name != name);
    if list.len() == before {
        return Ok(false);
    }
    let _ = std::fs::remove_dir_all(root.join(name));
    save_manifest(root, &list)?;
    Ok(true)
}

/// Turn a skill on or off. `false` when it is not installed there.
pub fn set_enabled(root: &Path, name: &str, enabled: bool) -> Result<bool, String> {
    let mut list = load_manifest(root);
    let Some(s) = list.iter_mut().find(|s| s.name == name) else {
        return Ok(false);
    };
    s.enabled = enabled;
    save_manifest(root, &list)?;
    Ok(true)
}

/// A skill the agents can use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub dir: PathBuf,
}

/// The enabled skills of the global folder and of the project; a project skill
/// wins over a global one with the same name.
pub fn active_skills(global: Option<&Path>, project: &Path) -> Vec<Skill> {
    let project_root = project.join(PROJECT_SKILLS_DIR);
    let mut out: Vec<Skill> = Vec::new();
    for root in [Some(project_root.as_path()), global].into_iter().flatten() {
        for s in load_manifest(root).into_iter().filter(|s| s.enabled) {
            let dir = root.join(&s.name);
            if dir.join(SKILL_FILE).is_file() && !out.iter().any(|o| o.name == s.name) {
                out.push(Skill {
                    name: s.name,
                    description: s.description,
                    dir,
                });
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The list of skills in each request: names and short descriptions only.
pub fn skills_prompt(skills: &[Skill]) -> Option<String> {
    if skills.is_empty() {
        return None;
    }
    let mut s = String::from(
        "SKILLS (installed by the owner; when one fits your task, read it with use_skill first and follow it):",
    );
    for k in skills.iter().take(SKILLS_IN_PROMPT) {
        let d: String = k.description.chars().take(DESCRIPTION_IN_PROMPT).collect();
        s.push_str(&format!("\n- {}: {d}", k.name));
    }
    Some(s)
}

/// The `use_skill` tool, offered to every agent when skills are installed.
pub fn use_skill_tool() -> ToolDef {
    ToolDef {
        name: "use_skill".into(),
        description:
            "Read an installed skill: its SKILL.md and the list of its files, or one of its files."
                .into(),
        parameters: json!({"type": "object", "properties": {
            "name": {"type": "string", "description": "skill name from the SKILLS list"},
            "file": {"type": "string", "description": "optional: a file of the skill, e.g. scripts/check.py"}},
            "required": ["name"]}),
    }
}

/// What `use_skill` returns: `SKILL.md` and the skill's files, or one file.
pub fn read_skill(skill: &Skill, file: Option<&str>) -> Result<String, String> {
    match file.map(str::trim).filter(|f| !f.is_empty()) {
        None => {
            let text =
                std::fs::read_to_string(skill.dir.join(SKILL_FILE)).map_err(|e| e.to_string())?;
            let mut files = Vec::new();
            list_files(&skill.dir, &skill.dir, &mut files);
            files.retain(|f| f != SKILL_FILE);
            let mut out = cut_middle(&text, SKILL_TEXT_LIMIT);
            if !files.is_empty() {
                out.push_str(&format!(
                    "\n\nFiles of this skill (read one with use_skill and \"file\"): {}",
                    files.join(", ")
                ));
            }
            Ok(out)
        }
        Some(f) => {
            let rel = wardcode_sandbox::validate_rel_path(f).map_err(|e| e.to_string())?;
            let text = std::fs::read_to_string(skill.dir.join(&rel))
                .map_err(|_| format!("no file {rel} in skill {}", skill.name))?;
            Ok(cut_middle(&text, SKILL_TEXT_LIMIT))
        }
    }
}

fn list_files(base: &Path, dir: &Path, out: &mut Vec<String>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        if p.is_dir() {
            list_files(base, &p, out);
        } else if let Ok(rel) = p.strip_prefix(base) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

// ---- Skills the Boss finds and installs himself (D-057) ----

/// Repositories the Boss installs from without asking; the owner adds more with
/// `/skills trust owner/repo`.
pub const DEFAULT_TRUSTED: [&str; 2] = ["anthropics/skills", "obra/superpowers"];
/// Setting with the owner's extra trusted repositories, one `owner/repo` per line.
pub const TRUSTED_SETTING: &str = "skills_trusted";
/// A downloaded catalog is used this long before it is downloaded again.
const CATALOG_FRESH_SECS: u64 = 24 * 3600;
/// Results of one `find_skills`.
pub const FIND_LIMIT: usize = 8;

/// The trusted repositories: the defaults and the owner's (setting text, one per line).
pub fn trusted_repos(setting: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = DEFAULT_TRUSTED.iter().map(|s| s.to_string()).collect();
    for line in setting.unwrap_or_default().lines().map(str::trim).filter(|l| !l.is_empty()) {
        let repo = repo_of(line);
        if !out.iter().any(|o| o.eq_ignore_ascii_case(&repo)) {
            out.push(repo);
        }
    }
    out
}

/// `owner/repo` of a source spec (`owner/repo/path`, a GitHub link), lower-case.
pub fn repo_of(spec: &str) -> String {
    match parse_source(spec) {
        Ok(s) => s.label.split('/').take(2).collect::<Vec<_>>().join("/").to_ascii_lowercase(),
        Err(_) => spec.trim().to_ascii_lowercase(),
    }
}

/// Whether `spec` comes from one of the `trusted` repositories.
pub fn is_trusted(spec: &str, trusted: &[String]) -> bool {
    let repo = repo_of(spec);
    trusted.iter().any(|t| t.eq_ignore_ascii_case(&repo))
}

/// A skill of a trusted repository, offered by `find_skills`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogSkill {
    pub repo: String,
    pub commit: String,
    pub skill: FoundSkill,
}

/// Where the Boss's skill tools work: the folders and the trusted repositories.
#[derive(Debug, Clone)]
pub struct SkillHub {
    /// Skills for all projects (only read, to keep the list the agents see whole).
    pub global: Option<PathBuf>,
    /// The project folder; skills go to its `.wardcode/skills`.
    pub project: PathBuf,
    /// Downloaded catalogs of trusted repositories.
    pub cache: PathBuf,
    pub trusted: Vec<String>,
}

impl SkillHub {
    /// Every skill of every trusted repository (downloaded once a day). Repositories
    /// that cannot be downloaded are named in the second list.
    pub async fn catalog(&self) -> (Vec<CatalogSkill>, Vec<String>) {
        let mut all = Vec::new();
        let mut failed = Vec::new();
        for repo in &self.trusted {
            match self.repo_catalog(repo).await {
                Ok(mut skills) => all.append(&mut skills),
                Err(e) => failed.push(format!("{repo}: {e}")),
            }
        }
        (all, failed)
    }

    async fn repo_catalog(&self, repo: &str) -> Result<Vec<CatalogSkill>, String> {
        let dir = self.cache.join(repo.replace('/', "__"));
        let stamp = dir.join(".wardcode-commit");
        let fresh = std::fs::metadata(&stamp)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age.as_secs() < CATALOG_FRESH_SECS);
        if !fresh {
            let source = parse_source(repo)?;
            let fetched = fetch(&source, &self.cache).await?;
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::rename(&fetched.dir, &dir).map_err(|e| e.to_string())?;
            std::fs::write(&stamp, &fetched.commit).map_err(|e| e.to_string())?;
        }
        let commit = std::fs::read_to_string(&stamp).unwrap_or_default().trim().to_string();
        Ok(find_skills(&dir)
            .into_iter()
            .map(|skill| CatalogSkill { repo: repo.to_string(), commit: commit.clone(), skill })
            .collect())
    }

    /// Install a catalog skill into the project.
    pub fn install(&self, c: &CatalogSkill) -> Result<(), String> {
        install(&self.project.join(PROJECT_SKILLS_DIR), &c.skill, &c.repo, &c.commit)
    }

    /// The skills the agents use now.
    pub fn active(&self) -> Vec<Skill> {
        active_skills(self.global.as_deref(), &self.project)
    }
}

fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3)
        .map(str::to_string)
        .collect()
}

/// Catalog skills matching `query`, best first: a query word in the name counts more
/// than one in the description. Nothing matches an empty query.
pub fn search_catalog<'a>(catalog: &'a [CatalogSkill], query: &str) -> Vec<&'a CatalogSkill> {
    let q = words(query);
    let mut scored: Vec<(usize, &CatalogSkill)> = catalog
        .iter()
        .filter_map(|c| {
            let name = words(&c.skill.name);
            let desc = words(&c.skill.description);
            // "test" finds "testing", but "for" does not find "forms".
            let close = |a: &str, b: &str| a == b || (a.chars().count().min(b.chars().count()) >= 4 && (a.starts_with(b) || b.starts_with(a)));
            let hit = |w: &String, ws: &[String]| ws.iter().any(|x| close(w, x));
            let score: usize = q.iter().map(|w| 3 * usize::from(hit(w, &name)) + usize::from(hit(w, &desc))).sum();
            (score > 0).then_some((score, c))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.skill.name.cmp(&b.1.skill.name)));
    scored.into_iter().map(|(_, c)| c).take(FIND_LIMIT).collect()
}

/// What `find_skills` returns.
pub fn format_found(found: &[&CatalogSkill], installed: &[Skill], failed: &[String]) -> String {
    let mut out = if found.is_empty() {
        "no skill fits; try other words, or go on without one".to_string()
    } else {
        let mut s = String::from("Skills from trusted repositories (install one with install_skill):");
        for c in found {
            let d: String = c.skill.description.chars().take(DESCRIPTION_IN_PROMPT).collect();
            let mark = if installed.iter().any(|i| i.name == c.skill.name) { " [installed]" } else { "" };
            s.push_str(&format!("\n- {} ({}){mark}: {d}", c.skill.name, c.repo));
        }
        s
    };
    if !failed.is_empty() {
        out.push_str(&format!("\nCould not download: {}", failed.join("; ")));
    }
    out
}
