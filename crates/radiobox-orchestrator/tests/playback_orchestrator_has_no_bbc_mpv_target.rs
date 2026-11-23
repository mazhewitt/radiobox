//! Source guard: BBC playback lives in the resolver, so the orchestrator's
//! production source carries no playback-target enum and never invokes mpv.

use std::fs;
use std::path::{Path, PathBuf};

const FORBIDDEN: &[&str] = &["PlaybackTarget", "LocalMpv", "VmMpv", "spawn_mpv"];

fn src_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn is_test_or_stub_file(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name == "tests.rs"
        || name.ends_with("_tests.rs")
        || name.ends_with("_test.rs")
        || path.components().any(|c| c.as_os_str() == "tests" || c.as_os_str() == "migration_stubs")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("read src dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Mirrors the `exec.*mpv` alternative of the scenario's grep: `exec` followed
/// later on the same line by `mpv`.
fn line_execs_mpv(line: &str) -> bool {
    line.find("exec")
        .is_some_and(|i| line[i + "exec".len()..].contains("mpv"))
}

fn offending_lines(files: &[PathBuf]) -> Vec<String> {
    let mut hits = Vec::new();
    for file in files.iter().filter(|f| !is_test_or_stub_file(f)) {
        let text = fs::read_to_string(file).expect("read source file");
        for (n, line) in text.lines().enumerate() {
            if FORBIDDEN.iter().any(|s| line.contains(s)) || line_execs_mpv(line) {
                hits.push(format!("{}:{}: {}", file.display(), n + 1, line.trim()));
            }
        }
    }
    hits
}

// spec: playback/orchestrator-has-no-bbc-playback-target-enum-or-mpv-invocation
#[test]
fn orchestrator_src_has_no_bbc_playback_target_or_mpv_invocation() {
    let src = src_dir();
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    assert!(
        files.iter().any(|f| f.ends_with("lib.rs")),
        "guard must scan the real orchestrator src/ (found {} files)",
        files.len()
    );

    let hits = offending_lines(&files);
    assert!(
        hits.is_empty(),
        "orchestrator production source mentions a BBC playback target or execs mpv:\n{}",
        hits.join("\n")
    );

    assert!(
        !src.join("playback.rs").exists(),
        "src/playback.rs must not exist as production code"
    );
    assert!(
        !src.join("playback").exists(),
        "src/playback/ must not exist as production code"
    );
}

#[test]
fn exec_mpv_matcher_follows_the_scenario_grep() {
    assert!(!line_execs_mpv(r#"Command::new("mpv").exec()"#));
    assert!(line_execs_mpv(r#"execvp("mpv", args)"#));
    assert!(line_execs_mpv("exec mpv --no-video"));
    assert!(!line_execs_mpv("let mpv = 1;"));
}
