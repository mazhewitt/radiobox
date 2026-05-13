//! Structural tests for the LLM aggregator.
//!
//! Slice S3 deliberately drifts the assembled prompt + tool list from the
//! pre-S2.5 baseline (playback_control schema/prompt widened, refuse-rule
//! removed from SHARED_FOOTER), so the content-equivalence snapshot tests
//! from S2.5 are gone. The structural guards below survive:
//!
//! - no monolithic SYSTEM_PROMPT / tool_definitions globals
//! - each tool contributed by exactly one skill (no double-registration)
//!
//! Wire-format invariants for the assembled prompt + tools (playback enum,
//! mandatory `heard_text`, SHARED_FOOTER carries cross-skill rules, no
//! refuse-rule) live in [`radiobox_common::skill_prompts`] tests.

use std::collections::HashMap;

use super::build_llm_aggregate;

/// Grep-based guard: the pre-S2.5 monolithic `SYSTEM_PROMPT` const and
/// `tool_definitions()` function must not exist anywhere in the
/// workspace. Catches accidental reintroduction during follow-up work.
#[test]
fn pre_s25_globals_are_removed_from_workspace() {
    use std::path::PathBuf;
    use std::process::Command;

    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("workspace root")
        .to_path_buf();

    let banned = [
        // The old top-level prompt constant in radiobox-voice.
        (r"pub const SYSTEM_PROMPT", "crates/radiobox-voice/src"),
        // The old global tool-list aggregator in radiobox-common.
        (r"pub fn tool_definitions", "crates/radiobox-common/src"),
    ];

    for (pattern, dir) in banned {
        let path = workspace_root.join(dir);
        let output = Command::new("grep")
            .arg("-rn")
            .arg("--include=*.rs")
            .arg(pattern)
            .arg(&path)
            .output()
            .expect("invoke grep");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.is_empty(),
            "found banned global `{pattern}` in {}:\n{stdout}",
            path.display()
        );
    }
}

#[test]
fn per_skill_tool_ownership_is_exclusive() {
    let aggregate = build_llm_aggregate();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for tool in aggregate.tools() {
        let name = tool["function"]["name"]
            .as_str()
            .expect("tool has name")
            .to_string();
        *counts.entry(name).or_insert(0) += 1;
    }
    let duplicates: Vec<_> = counts.iter().filter(|(_, n)| **n > 1).collect();
    assert!(
        duplicates.is_empty(),
        "tools contributed by more than one skill: {duplicates:?}"
    );
}
