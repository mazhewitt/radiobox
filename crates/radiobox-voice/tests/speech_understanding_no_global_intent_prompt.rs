//! `speech-understanding`: the pre-split global intent prompt and the
//! global tool-list union stay deleted. No public module-level
//! `SYSTEM_PROMPT` in `radiobox-voice`, no `tool_definitions()` in
//! `radiobox-common`; private non-intent prompts (the ranker's) are allowed.

use std::fs;
use std::path::{Path, PathBuf};

fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("read src dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn lines_matching(dir: &Path, pred: impl Fn(&str) -> bool) -> Vec<String> {
    let mut files = Vec::new();
    rust_sources(dir, &mut files);
    let mut hits = Vec::new();
    for f in files {
        let text = fs::read_to_string(&f).expect("read source");
        for (i, line) in text.lines().enumerate() {
            if pred(line.trim_start()) {
                hits.push(format!("{}:{}: {line}", f.display(), i + 1));
            }
        }
    }
    hits
}

// spec: speech-understanding/global-system-prompt-and-tool-definitions-remain-absent
#[test]
fn global_system_prompt_and_tool_definitions_stay_absent() {
    let crates = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .to_path_buf();
    let voice_src = crates.join("radiobox-voice/src");
    let common_src = crates.join("radiobox-common/src");

    let public_prompt = lines_matching(&voice_src, |l| {
        l.starts_with("pub") && l.contains("const SYSTEM_PROMPT")
    });
    assert!(public_prompt.is_empty(), "global intent prompt: {public_prompt:?}");

    let union_fn = lines_matching(&common_src, |l| l.contains("fn tool_definitions"));
    assert!(union_fn.is_empty(), "global tool union: {union_fn:?}");

    // The rule does not reach private non-intent prompts: the ranker's
    // private SYSTEM_PROMPT exists and is not flagged above.
    let private_ranker = lines_matching(&voice_src, |l| {
        l.starts_with("const SYSTEM_PROMPT")
    });
    assert!(
        private_ranker.iter().any(|h| h.contains("ranker.rs")),
        "expected the ranker's private prompt: {private_ranker:?}"
    );
}
