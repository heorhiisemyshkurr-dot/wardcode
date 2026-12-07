//! `@file` in a message (D-065): the owner points the team at project files, with the
//! names completed from the project folder.

use std::path::Path;

/// Files listed at most, so a huge folder does not stall the box.
pub const MAX_FILES: usize = 5_000;

/// Folders never offered: Git's own, WardCode's own, dependencies and build output.
fn skipped_dir(name: &str) -> bool {
    name == ".git"
        || name == wardcode_sandbox::OWNER_DIR
        || wardcode_git::GENERATED.iter().any(|g| g.strip_suffix('/') == Some(name))
}

fn skipped_file(name: &str) -> bool {
    wardcode_git::GENERATED.iter().any(|g| match g.strip_prefix('*') {
        Some(ext) => name.ends_with(ext),
        None => !g.ends_with('/') && *g == name,
    })
}

/// The project's files, relative with "/", sorted.
pub fn project_files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                if !skipped_dir(&name) {
                    dirs.push(entry.path());
                }
            } else if kind.is_file() && !skipped_file(&name) {
                if let Ok(rel) = entry.path().strip_prefix(root) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
                if out.len() >= MAX_FILES {
                    out.sort();
                    return out;
                }
            }
        }
    }
    out.sort();
    out
}

/// Files for what follows "@" in `word`: paths that start with it first, then names that
/// start with it, then paths that contain it (case does not matter). `None` when `word`
/// is not an "@" mention.
pub fn matching_files<'a>(files: &'a [String], word: &str) -> Option<Vec<&'a String>> {
    let typed = word.strip_prefix('@')?.to_lowercase();
    let rank = |f: &String| {
        let path = f.to_lowercase();
        let name = path.rsplit('/').next().unwrap_or_default().to_string();
        if path.starts_with(&typed) {
            Some(0)
        } else if name.starts_with(&typed) {
            Some(1)
        } else if path.contains(&typed) {
            Some(2)
        } else {
            None
        }
    };
    let mut found: Vec<(u8, &String)> = files.iter().filter_map(|f| rank(f).map(|r| (r, f))).collect();
    found.sort_by_key(|(r, f)| (*r, f.len(), f.as_str()));
    Some(found.into_iter().map(|(_, f)| f).collect())
}
