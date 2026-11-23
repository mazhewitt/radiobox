//! Workspace guard: the `calculate` and `convert` tool schemas are defined
//! once, in `crates/radiobox-common/src/skill_prompts.rs`, and no other
//! crate's source redefines either inline. Test files are skipped: their
//! `"name": "calculate"` hits are scripted LLM tool calls, not schemas.

use std::fs;
use std::path::{Path, PathBuf};

fn workspace_crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn rust_sources_under(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_sources_under(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Every `"name": "<tool>"` line in the `src/` tree of every workspace crate,
/// as (crate-relative path, line number).
fn schema_name_sites(tool: &str) -> Vec<(String, usize)> {
    let crates = workspace_crates_dir();
    let mut files = Vec::new();
    for krate in fs::read_dir(&crates).unwrap() {
        let src = krate.unwrap().path().join("src");
        if src.is_dir() {
            rust_sources_under(&src, &mut files);
        }
    }
    let mut sites = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        for (i, line) in text.lines().enumerate() {
            let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
            if compact.contains(&format!("name\":\"{tool}\"")) {
                let rel = file.strip_prefix(&crates).unwrap().to_string_lossy().into_owned();
                sites.push((rel, i + 1));
            }
        }
    }
    sites
}

// spec: speech-understanding/one-definition-site
#[test]
fn calculate_and_convert_schemas_are_defined_only_in_skill_prompts() {
    for tool in ["calculate", "convert"] {
        let sites = schema_name_sites(tool);
        assert_eq!(
            sites.len(),
            1,
            "expected exactly one `{tool}` schema definition in crate sources, found {sites:?}"
        );
        assert_eq!(
            sites[0].0, "radiobox-common/src/skill_prompts.rs",
            "`{tool}` schema must live in radiobox-common skill_prompts.rs, found {sites:?}"
        );
    }
}
