//! Content-resolution-service guards over the orchestrator's own source.

use std::path::{Path, PathBuf};

const SRC: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src");

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read src dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

/// Production text of a source file: test-only files are dropped, and each
/// item a `#[cfg(test)]` guards (a `mod x_tests;` line, a test-only const, a
/// `mod tests { ... }` block) is skipped, and only that item. Comment lines
/// are skipped so doc prose naming `/resolve` does not count as a caller.
fn production_lines(path: &Path) -> Vec<(usize, String)> {
    let name = path.file_name().unwrap().to_string_lossy();
    if name.ends_with("_tests.rs")
        || name == "tests.rs"
        || name == "tests_common.rs"
        || name == "testutil.rs"
    {
        return Vec::new();
    }
    let src = std::fs::read_to_string(path).expect("read source");
    let lines: Vec<&str> = src.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim_start();
        if let Some(rest) = trimmed.strip_prefix("#[cfg(test)]") {
            i = end_of_guarded_item(&lines, i, rest);
            continue;
        }
        if !trimmed.starts_with("//") {
            out.push((i + 1, lines[i].to_string()));
        }
        i += 1;
    }
    out
}

/// Index of the first line after the item that the `#[cfg(test)]` on line
/// `at` guards; `rest` is the text after the attribute on that same line.
/// Further attributes and blank or comment lines before the item are part of
/// it. The item ends at a `;` before any brace opens, or where its outermost
/// brace closes.
fn end_of_guarded_item(lines: &[&str], at: usize, rest: &str) -> usize {
    let mut depth: i32 = 0;
    let mut opened = false;
    let mut i = at;
    let mut text = rest;
    loop {
        let t = text.trim();
        if !(t.is_empty() || t.starts_with("#[") || t.starts_with("//")) {
            for c in t.chars() {
                match c {
                    '{' => {
                        depth += 1;
                        opened = true;
                    }
                    '}' => depth -= 1,
                    _ => {}
                }
            }
            if (opened && depth <= 0) || (!opened && t.ends_with(';')) {
                return i + 1;
            }
        }
        i += 1;
        if i >= lines.len() {
            return i;
        }
        text = lines[i];
    }
}

/// Every resolver path a file builds with `format!("{}/<path>", ...)`.
fn built_paths(path: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for (_, line) in production_lines(path) {
        let mut rest = line.as_str();
        while let Some(at) = rest.find("format!(\"{}/") {
            let tail = &rest[at + "format!(\"{}".len()..];
            let end = tail.find('"').expect("closing quote");
            out.push(tail[..end].to_string());
            rest = &tail[end..];
        }
    }
    out
}

/// The scan reads past an early `#[cfg(test)] mod x_tests;` (or test-only
/// const) to the end of the production code, so a caller added below one is
/// still seen.
// spec: content-resolution-service/orchestrator-does-not-call-resolve-on-the-playback-path
#[test]
fn production_scan_reads_past_early_cfg_test_items() {
    for rel in ["skills/mod.rs", "http/listen/mod.rs", "conversation.rs"] {
        let path = Path::new(SRC).join(rel);
        let total = std::fs::read_to_string(&path).expect("read source").lines().count();
        let last = production_lines(&path).last().map(|(n, _)| *n).unwrap_or(0);
        assert!(
            last * 10 >= total * 9,
            "{rel}: scan stopped at line {last} of {total}"
        );
    }
    // A trailing `mod tests { ... }` block is still left out.
    // (playback_memory.rs: playback_control's own block moved to a sibling
    // file on 2026-11-24.)
    let path = Path::new(SRC).join("playback_memory.rs");
    let src = std::fs::read_to_string(&path).expect("read source");
    let tests_at = src
        .lines()
        .position(|l| l.trim() == "mod tests {")
        .expect("playback_memory.rs has an inline tests block")
        + 1;
    let scanned = production_lines(&path);
    assert!(
        !scanned.iter().any(|(n, _)| *n == tests_at + 1),
        "the line after `mod tests {{` was scanned as production"
    );
}

// spec: content-resolution-service/orchestrator-does-not-call-resolve-on-the-playback-path
#[test]
fn orchestrator_has_no_production_caller_of_post_resolve() {
    let mut files = Vec::new();
    rust_files(Path::new(SRC), &mut files);
    assert!(files.len() > 50, "scan found too few files: {}", files.len());

    let mut offenders = Vec::new();
    for file in &files {
        for (n, line) in production_lines(file) {
            let mut rest = line.as_str();
            while let Some(at) = rest.find("/resolve") {
                let after = &rest[at + "/resolve".len()..];
                // `/resolve/candidates` and `/resolve/chosen` are the allowed
                // sub-routes; bare `/resolve` is the debug-only side door.
                let next = after.chars().next();
                let is_word = next.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-');
                if next != Some('/') && !is_word {
                    offenders.push(format!("{}:{n}: {}", file.display(), line.trim()));
                }
                rest = after;
            }
        }
    }
    assert!(offenders.is_empty(), "production code references bare /resolve:\n{}", offenders.join("\n"));
}

// spec: content-resolution-service/orchestrator-does-not-call-resolve-on-the-playback-path
#[test]
fn play_and_candidates_modules_call_only_the_playback_routes() {
    let allowed = ["/play", "/resolve/candidates", "/resolve/chosen", "/play/chosen"];
    let dir = Path::new(SRC).join("resolve");

    let play = built_paths(&dir.join("play.rs"));
    assert_eq!(play, vec!["/play".to_string()], "play.rs resolver routes");

    let candidates = built_paths(&dir.join("candidates.rs"));
    assert_eq!(
        candidates,
        vec!["/resolve/candidates".to_string(), "/resolve/chosen".to_string(), "/play/chosen".to_string()],
        "candidates.rs resolver routes"
    );
    for p in play.iter().chain(candidates.iter()) {
        assert!(allowed.contains(&p.as_str()), "{p} is not a playback-path route");
    }
}
