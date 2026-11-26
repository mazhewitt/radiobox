//! Speech understanding resolves utterances to commands; spoken
//! confirmation, tier selection, resolver calls and playback are
//! orchestrator behaviour. These guards scan the radiobox-voice production
//! sources (comments and trailing `#[cfg(test)]` modules stripped) and fail
//! if the crate grows a code path that reaches Piper / the TTS service, the
//! resolver, or any HTTP service other than Ollama (and the corpus-replay
//! Loki push).

use std::fs;
use std::path::{Path, PathBuf};

fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("read src dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// Code text of one source line: drops whole-line `//` comments (line and
/// doc) and trailing ` // ` comments, keeping `//` inside URLs.
fn code_part(line: &str) -> &str {
    if line.trim_start().starts_with("//") {
        return "";
    }
    match line.find(" // ") {
        Some(idx) => &line[..idx],
        None => line,
    }
}

/// Production code lines of every source file: (file name, line number,
/// code text). Stops at the first `#[cfg(test)]`, where each file's unit
/// test module starts.
fn production_lines() -> Vec<(String, usize, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_sources(&src, &mut files);
    assert!(!files.is_empty(), "no sources found under {}", src.display());
    let mut out = Vec::new();
    for file in &files {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let text = fs::read_to_string(file).expect("read source");
        for (n, line) in text.lines().enumerate() {
            if line.trim_start().starts_with("#[cfg(test)]") {
                break;
            }
            out.push((name.clone(), n + 1, code_part(line).to_string()));
        }
    }
    out
}

/// URL paths written in string literals: a `/` followed by a letter at the
/// start of a literal or right after a `{...}` placeholder, as in
/// `"/api/chat"` or `"{}/api/chat"`. Scheme slashes (`http://`) are skipped.
fn literal_paths(code: &str) -> Vec<String> {
    let mut paths = Vec::new();
    for (i, literal) in code.split('"').enumerate() {
        if i % 2 == 0 {
            continue;
        }
        let bytes = literal.as_bytes();
        for (at, &b) in bytes.iter().enumerate() {
            let starts_path = b == b'/'
                && (at == 0 || bytes[at - 1] == b'}')
                && bytes.get(at + 1).is_some_and(|c| c.is_ascii_alphabetic());
            if starts_path {
                let path: String = literal[at..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '.'))
                    .collect();
                paths.push(path);
            }
        }
    }
    paths
}

/// Markers of a direct call to the local TTS service: Piper itself, the
/// orchestrator's TTS endpoints, and the TTS service configuration.
const TTS_CALL_MARKERS: &[&str] = &["piper", "/speak", "radiobox_tts_", "tts_url"];

/// Markers of tier selection, resolver calls and playback invocation, the
/// orchestrator machinery the speech-understanding layer must not duplicate.
const ORCHESTRATOR_MARKERS: &[&str] = &[
    "tier::",
    "resolver_url",
    "radiobox_resolver",
    "mpv",
    "playback_target",
    "/play",
    "/pause",
    "/stop",
    "/state",
    "/resolve",
];

/// HTTP paths the crate may request: Ollama's API, the Kev-4B ranker's
/// question endpoint (openspec change `kev-ranker`: a model call beside the
/// Gemma ranker, not TTS, resolver or playback) and the Loki push used by the
/// corpus-replay drift report.
const ALLOWED_PATH_PREFIXES: &[&str] = &["/api/", "/v1/systemone", "/loki/api/v1/push"];

/// Files that may build an HTTP client: the model callers (Ollama, and the Kev
/// ranker in `kev.rs`) and the Loki push.
const HTTP_CLIENT_FILES: &[&str] = &[
    "ollama.rs",
    "ranker.rs",
    "kev.rs",
    "results.rs",
    "corpus_replay.rs",
];

/// Environment the crate may read: Ollama and its own model settings.
const ALLOWED_ENV_VARS: &[&str] = &[
    "OLLAMA_BASE_URL",
    "RADIOBOX_VOICE_MODEL",
    "RADIOBOX_INTENT_LLM_DEADLINE_SECS",
];

fn find_markers(markers: &[&str]) -> Vec<String> {
    let mut offenders = Vec::new();
    for (file, n, code) in production_lines() {
        let code = code.to_ascii_lowercase();
        for marker in markers {
            if code.contains(marker) {
                offenders.push(format!("{file}:{n}: {}", code.trim()));
            }
        }
    }
    offenders
}

// spec: speech-understanding/spoken-confirmation-is-orchestrator-behavior-not-speech-understanding-behavior
#[test]
fn speech_understanding_crate_never_calls_piper_or_the_tts_service() {
    let offenders = find_markers(TTS_CALL_MARKERS);
    assert!(
        offenders.is_empty(),
        "radiobox-voice must only resolve utterances to commands; TTS belongs to the orchestrator:\n{}",
        offenders.join("\n")
    );
}

// spec: speech-understanding/spoken-confirmation-is-orchestrator-behavior-not-speech-understanding-behavior
#[test]
fn speech_understanding_crate_does_not_select_tiers_call_the_resolver_or_drive_playback() {
    let offenders = find_markers(ORCHESTRATOR_MARKERS);
    assert!(
        offenders.is_empty(),
        "radiobox-voice must only resolve utterances to commands; tiers, resolver and playback belong to the orchestrator:\n{}",
        offenders.join("\n")
    );

    let manifest = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
        .expect("read Cargo.toml");
    let deps = manifest
        .split("[dependencies]")
        .nth(1)
        .and_then(|rest| rest.split("\n[").next())
        .expect("[dependencies] table");
    let local_deps: Vec<&str> = deps
        .lines()
        .filter(|l| l.contains("path ="))
        .map(|l| l.split('=').next().unwrap().trim())
        .collect();
    assert_eq!(
        local_deps,
        vec!["radiobox-common"],
        "radiobox-voice may depend on no workspace crate but radiobox-common"
    );
}

// spec: speech-understanding/spoken-confirmation-is-orchestrator-behavior-not-speech-understanding-behavior
#[test]
fn speech_understanding_crate_talks_http_only_to_ollama_and_loki() {
    let mut offenders = Vec::new();
    let mut client_sites = 0;
    let mut ollama_chat_paths = 0;
    for (file, n, code) in production_lines() {
        for path in literal_paths(&code) {
            if path == "/api/chat" {
                ollama_chat_paths += 1;
            }
            if !ALLOWED_PATH_PREFIXES.iter().any(|p| path.starts_with(p)) {
                offenders.push(format!("{file}:{n}: request path {path}"));
            }
        }
        let builds_client = ["reqwest::Client", "reqwest::get", "reqwest::blocking", "Client::new"]
            .iter()
            .any(|m| code.contains(m));
        if builds_client {
            client_sites += 1;
            if !HTTP_CLIENT_FILES.contains(&file.as_str()) {
                offenders.push(format!("{file}:{n}: HTTP client outside the Ollama/Loki callers"));
            }
        }
        let mut rest = code.as_str();
        while let Some(at) = rest.find("env::var(\"") {
            let tail = &rest[at + "env::var(\"".len()..];
            let name = tail.split('"').next().unwrap_or_default();
            if !ALLOWED_ENV_VARS.contains(&name) {
                offenders.push(format!("{file}:{n}: reads {name}"));
            }
            rest = tail;
        }
    }
    // The scan must see the crate's real Ollama traffic, or it proves nothing.
    assert!(client_sites > 0, "no HTTP client construction found; the scan is blind");
    assert!(ollama_chat_paths > 0, "no Ollama /api/chat path found; the scan is blind");
    assert!(
        offenders.is_empty(),
        "radiobox-voice may only call Ollama (and push corpus-replay drift to Loki):\n{}",
        offenders.join("\n")
    );
}
