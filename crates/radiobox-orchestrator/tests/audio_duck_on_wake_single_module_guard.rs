//! Source-layout guard: the listen-window liveness state (token counter,
//! `PlaybackIntent` field, chime duck flag) lives in `src/conversation.rs`
//! with private fields, and every HTTP / WhatsApp / skill entry point and
//! the watchdog reach it only through `Conversation`'s public methods.

use std::path::{Path, PathBuf};

const SRC: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src");

fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read source dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).expect("read source")
}

/// The owning module: `conversation.rs` plus its `#[path]` child test module.
fn is_owner(path: &Path) -> bool {
    let rel = path.strip_prefix(SRC).unwrap().to_string_lossy().to_string();
    rel == "conversation.rs" || rel == "conversation_tests.rs"
}

/// Direct state manipulation outside the owner: naming `ConversationState`,
/// holding a mutable / stored `PlaybackIntent`, or a `.chime_ducked` /
/// `.counter` field access (a method call such as `.mark_chime_ducked()` is fine).
fn direct_state_touches(src: &str) -> Vec<String> {
    let mut hits = Vec::new();
    for (n, line) in src.lines().enumerate() {
        let forbidden = ["ConversationState", "intent: PlaybackIntent", "mut PlaybackIntent", "Mutex<PlaybackIntent"];
        if forbidden.iter().any(|f| line.contains(f)) {
            hits.push(format!("{}: {}", n + 1, line.trim()));
            continue;
        }
        for field in [".chime_ducked", ".counter"] {
            let mut rest = line;
            while let Some(at) = rest.find(field) {
                let after = &rest[at + field.len()..];
                let next = after.chars().next();
                let is_ident = matches!(next, Some(c) if c.is_alphanumeric() || c == '_');
                if !is_ident && next != Some('(') {
                    hits.push(format!("{}: {}", n + 1, line.trim()));
                }
                rest = after;
            }
        }
    }
    hits
}

// spec: audio-duck-on-wake/all-http-and-watchdog-entry-points-route-through-the-single-module
#[test]
fn listen_window_state_is_private_to_conversation_and_reached_only_via_its_methods() {
    let mut paths = Vec::new();
    rust_sources(Path::new(SRC), &mut paths);
    assert!(!paths.is_empty(), "no Rust sources under {SRC}");

    // THEN every match is inside the owning module's source file.
    for path in paths.iter().filter(|p| !is_owner(p)) {
        let hits = direct_state_touches(&read(path));
        assert!(hits.is_empty(), "{} touches listen-window state directly: {hits:#?}", path.display());
    }

    // AND the state's fields are private to the module.
    let owner = read(&Path::new(SRC).join("conversation.rs"));
    let start = owner.find("\nstruct ConversationState {").expect("private ConversationState in conversation.rs");
    let body = &owner[start..start + owner[start..].find("\n}").expect("struct end")];
    for field in ["counter:", "current:", "intent:", "chime_ducked:"] {
        let decl = body.lines().find(|l| l.trim_start().trim_start_matches("pub(crate) ").trim_start_matches("pub ").starts_with(field));
        let decl = decl.unwrap_or_else(|| panic!("ConversationState lacks field {field}"));
        assert!(!decl.contains("pub"), "field is not private: {decl}");
    }
    let conv = owner.find("pub struct Conversation {").expect("Conversation struct");
    let conv_body = &owner[conv..conv + owner[conv..].find("\n}").unwrap()];
    for line in conv_body.lines().skip(1) {
        assert!(!line.trim_start().starts_with("pub"), "Conversation field is public: {line}");
    }

    // The watchdog task is spawned by `Conversation::start` inside the module
    // and nowhere else drives its verdict.
    let start_fn = owner.find("pub async fn start(").expect("Conversation::start");
    let start_body = &owner[start_fn..start_fn + owner[start_fn..].find("\n    }\n").unwrap()];
    assert!(start_body.contains("tokio::spawn"), "watchdog is not spawned in Conversation::start");
    for path in paths.iter().filter(|p| !is_owner(p)) {
        assert!(!read(path).contains("watchdog_verdict"), "{} drives the watchdog", path.display());
    }

    // AND each named entry point reaches the state through the public methods.
    let entry_points: &[(&str, &[&str])] = &[
        ("http/listening.rs", &["conversation.start(", "conversation.mark_chime_ducked(", "conversation.cancel("]),
        ("http/say.rs", &["conversation."]),
        ("whatsapp_inbound.rs", &["conversation."]),
    ];
    for (rel, calls) in entry_points {
        let src = read(&Path::new(SRC).join(rel));
        for call in *calls {
            assert!(src.contains(call), "{rel} does not call {call}");
        }
    }
    let listen_dir = Path::new(SRC).join("http/listen");
    let listen_uses = paths
        .iter()
        .filter(|p| p.starts_with(&listen_dir))
        .any(|p| read(p).contains("conversation.complete("));
    assert!(listen_uses, "http/listen/ never completes the listen window via Conversation::complete");
    let skills_dir = Path::new(SRC).join("skills");
    let skill_notes = paths
        .iter()
        .filter(|p| p.starts_with(&skills_dir))
        .any(|p| read(p).contains(".note_provider_playing("));
    assert!(skill_notes, "no skill records a provider as playing via Conversation::note_provider_playing");
}
