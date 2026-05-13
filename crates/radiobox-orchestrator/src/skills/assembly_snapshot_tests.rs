//! Snapshot tests for the LLM aggregator — the regression gate for
//! slice S2.5 ("per-skill prompt and toolset ownership").
//!
//! These tests assert that the prompt + tool list assembled from
//! per-skill `system_prompt_fragment()` / `tool_subset()` outputs is
//! content-equivalent (set-equal sentences for prompt;
//! sorted-by-tool-name JSON-equal for tools) to the pre-S2.5 baselines
//! captured from `main` immediately before this change landed.
//!
//! Whitespace-normalised line comparison (not byte-exact) is the
//! tolerance, because S2.5 deliberately re-groups bullets by skill
//! (BBC → Playback → NowPlaying → Shopping → Timer → StopEverything →
//! Weather) rather than the pre-S2.5 inline order. See design.md
//! "Risks / Trade-offs" for the rationale.

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

use super::build_llm_aggregate;

const PROMPT_BASELINE: &str = include_str!("snapshots/system_prompt_pre_s25.txt");
const TOOLS_BASELINE: &str = include_str!("snapshots/tool_definitions_pre_s25.json");

/// Normalise a prompt to a set of "logical" lines:
///  - blank lines dropped
///  - continuation lines (indented, no `-` bullet marker) joined onto the
///    previous logical line (the pre-S2.5 `concat!()` form wrapped bullets
///    across multiple physical lines; the per-skill fragments don't)
///  - internal whitespace runs collapsed to single spaces
///
/// Lets the comparison see content drift (added/removed lines, edited
/// wording) while ignoring whitespace and bullet-grouping reorderings.
fn line_set(s: &str) -> std::collections::HashSet<String> {
    let mut logical: Vec<String> = Vec::new();
    for line in s.lines() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            continue;
        }
        let is_indented = line.starts_with(' ') || line.starts_with('\t');
        let is_bullet = trimmed.starts_with("- ");
        if is_indented && !is_bullet && !logical.is_empty() {
            let last = logical.last_mut().unwrap();
            last.push(' ');
            last.push_str(trimmed);
        } else {
            logical.push(trimmed.to_string());
        }
    }
    logical
        .into_iter()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

#[test]
fn assembled_prompt_matches_pre_s25_baseline() {
    let aggregate = build_llm_aggregate();
    let assembled = aggregate.system_prompt();

    let assembled_lines = line_set(assembled);
    let baseline_lines = line_set(PROMPT_BASELINE);

    let missing: Vec<_> = baseline_lines
        .difference(&assembled_lines)
        .cloned()
        .collect();
    let extra: Vec<_> = assembled_lines
        .difference(&baseline_lines)
        .cloned()
        .collect();

    assert!(
        missing.is_empty() && extra.is_empty(),
        "assembled prompt drifts from pre-S2.5 baseline\nmissing in assembled (present in pre-S2.5):\n{}\nextra in assembled (absent from pre-S2.5):\n{}\n",
        missing.join("\n  "),
        extra.join("\n  ")
    );
}

#[test]
fn assembled_tools_match_pre_s25_baseline() {
    let aggregate = build_llm_aggregate();
    let assembled = aggregate.tools();

    let baseline: Vec<Value> =
        serde_json::from_str(TOOLS_BASELINE).expect("baseline tools JSON is valid");

    fn by_name(tools: &[Value]) -> BTreeMap<String, Value> {
        tools
            .iter()
            .map(|t| {
                let name = t["function"]["name"]
                    .as_str()
                    .expect("tool has name")
                    .to_string();
                (name, canonicalize(t.clone()))
            })
            .collect()
    }

    let assembled_by_name = by_name(assembled);
    let baseline_by_name = by_name(&baseline);

    assert_eq!(
        assembled_by_name.keys().collect::<Vec<_>>(),
        baseline_by_name.keys().collect::<Vec<_>>(),
        "tool name set differs from pre-S2.5 baseline"
    );

    for (name, expected) in &baseline_by_name {
        let actual = &assembled_by_name[name];
        assert_eq!(
            actual, expected,
            "tool '{name}' schema drifted from pre-S2.5 baseline"
        );
    }
}

/// Recursively sort all JSON-object keys so two semantically-equal
/// schemas compare equal even if serde decided to emit keys in a
/// different order.
fn canonicalize(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut sorted: BTreeMap<String, Value> = BTreeMap::new();
            for (k, v) in map {
                sorted.insert(k, canonicalize(v));
            }
            let m: serde_json::Map<String, Value> = sorted.into_iter().collect();
            Value::Object(m)
        }
        Value::Array(arr) => Value::Array(arr.into_iter().map(canonicalize).collect()),
        other => other,
    }
}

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
