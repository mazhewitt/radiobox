//! `GET /mcp/tools/now_playing` checked against the enumerated contract:
//! `result.state` is one of the known states, `result.source` (when present)
//! is one of `tier1`/`tier2`/`tier3`/`spotify`, and no URL appears anywhere
//! in the result — across every resolver `/state` contract case and Spotify.

use axum::http::StatusCode;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::spotify::Provider;
use radiobox_orchestrator::{http, server::ServerState};
use serde_json::{json, Value};
use std::sync::Arc;
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const STATES: [&str; 4] = ["idle", "playing", "paused", "stopped"];
const SOURCES: [&str; 4] = ["tier1", "tier2", "tier3", "spotify"];

async fn spawn(cfg: Config) -> (String, Arc<ServerState>) {
    let state = ServerState::new(cfg).expect("server state");
    let router = http::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (format!("http://{}", addr), state)
}

async fn config(dir: &TempDir, accounts: &MockServer, api_base: String, resolver: String) -> Config {
    let token_path = dir.path().join("spotify-token.json");
    std::fs::write(
        &token_path,
        json!({
            "refresh_token": "RT",
            "client_id": "test_client_id",
            "obtained_at": 0u64,
            "scopes": "user-modify-playback-state user-read-currently-playing",
        })
        .to_string(),
    )
    .unwrap();
    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT",
            "refresh_token": "RT",
            "expires_in": 3600,
            "token_type": "Bearer",
        })))
        .mount(accounts)
        .await;
    let mut cfg = Config {
        dry_run: false,
        whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
        spotify_token_path: token_path,
        resolver_url: resolver,
        ..Config::test_default()
    };
    cfg.subsystems.spotify_accounts_base = accounts.uri();
    cfg.subsystems.spotify_api_base = api_base;
    cfg
}

fn collect_strings<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
    match v {
        Value::String(s) => out.push(s),
        Value::Array(a) => a.iter().for_each(|x| collect_strings(x, out)),
        Value::Object(o) => o.values().for_each(|x| collect_strings(x, out)),
        _ => {}
    }
}

fn assert_enumerated(case: &str, body: &Value) {
    assert_eq!(body["ok"], true, "{case}: body {body}");
    let result = &body["result"];
    let state = result["state"].as_str().unwrap_or_else(|| panic!("{case}: no state in {body}"));
    assert!(STATES.contains(&state), "{case}: state {state:?} not enumerated");
    match &result["source"] {
        Value::Null => {}
        Value::String(s) => assert!(SOURCES.contains(&s.as_str()), "{case}: source {s:?} not enumerated"),
        other => panic!("{case}: source not a string or null: {other}"),
    }
    assert!(result.get("stream_url").is_none(), "{case}: stream_url in {result}");
    let mut strings = Vec::new();
    collect_strings(result, &mut strings);
    for s in strings {
        assert!(!s.contains("://"), "{case}: URL-shaped value {s:?} in {result}");
    }
}

// spec: mcp-tool-surface/test-fixtures-assert-state-and-source-not-url
#[tokio::test]
async fn now_playing_state_and_source_are_enumerated_values_never_urls() {
    let bbc_cases = [
        ("state/idle", "idle", None),
        ("state/stopped", "stopped", None),
        ("state/paused", "paused", Some("tier1")),
        ("state/playing-live", "playing", Some("tier2")),
        ("state/playing-on-demand", "playing", Some("tier1")),
    ];
    for (case, want_state, want_source) in bbc_cases {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(contract(case)))
            .mount(&resolver)
            .await;
        let cfg = config(&dir, &accounts, "http://127.0.0.1:9".into(), resolver.uri()).await;
        let (base, _state) = spawn(cfg).await;
        let r = reqwest::get(format!("{base}/mcp/tools/now_playing")).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK, "{case}");
        let body = r.json::<Value>().await.unwrap();
        assert_enumerated(case, &body);
        assert_eq!(body["result"]["state"], want_state, "{case}: {body}");
        assert_eq!(body["result"]["source"].as_str(), want_source, "{case}: {body}");
    }

    // Spotify current: source is the `spotify` enumerated value.
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/currently-playing"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "is_playing": true,
            "progress_ms": 61000,
            "item": {
                "name": "Come Together",
                "duration_ms": 259000,
                "artists": [{"name": "The Beatles"}],
                "album": {"name": "Abbey Road"}
            }
        })))
        .mount(&api)
        .await;
    let cfg = config(&dir, &accounts, api.uri(), "http://127.0.0.1:9".into()).await;
    let (base, state) = spawn(cfg).await;
    state.playback.switch_provider(Provider::Spotify).await;
    let r = reqwest::get(format!("{base}/mcp/tools/now_playing")).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let body = r.json::<Value>().await.unwrap();
    assert_enumerated("spotify", &body);
    assert_eq!(body["result"]["source"], "spotify", "{body}");
}

// ---------------------------------------------------------------------------
// Guard over the test suite itself: no test that asserts `now_playing`
// results may assert a URL prefix or a specific URL string. Scans every Rust
// test file that mentions `now_playing` and the resolver contract suite
// (which generates the `/state` shapes `now_playing` is built from), pulls out
// each assertion statement, and fails on a URL-shaped string literal in one.

/// One assertion statement: where it starts and the string literals inside it.
struct Assertion {
    line: usize,
    text: String,
    literals: Vec<String>,
}

/// Reads one string literal starting at `i` (on its opening delimiter);
/// returns its contents and the index just past the closing delimiter.
fn read_literal(chars: &[char], mut i: usize) -> (String, usize) {
    let mut hashes = 0;
    let raw = chars[i] == 'r';
    if raw {
        i += 1;
        while chars[i] == '#' {
            hashes += 1;
            i += 1;
        }
    }
    let quote = chars[i];
    i += 1;
    let mut s = String::new();
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && !raw {
            if i + 1 < chars.len() {
                s.push(chars[i + 1]);
            }
            i += 2;
            continue;
        }
        if c == quote && chars[i + 1..].iter().take(hashes).filter(|&&h| h == '#').count() == hashes {
            return (s, i + 1 + hashes);
        }
        s.push(c);
        i += 1;
    }
    (s, i)
}

/// Splits `src` into assertion statements. `ts` selects TypeScript lexing
/// (`'`/`` ` `` strings, `expect(...)` chains) over Rust (`assert*!(...)`).
fn assertions(src: &str, ts: bool) -> Vec<Assertion> {
    let chars: Vec<char> = src.chars().collect();
    let line_of = |i: usize| chars[..i].iter().filter(|&&c| c == '\n').count() + 1;
    let is_string_start = |i: usize| -> bool {
        let c = chars[i];
        if c == '"' || (ts && (c == '\'' || c == '`')) {
            return true;
        }
        if !ts && c == 'r' && (i == 0 || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_')) {
            let mut j = i + 1;
            while j < chars.len() && chars[j] == '#' {
                j += 1;
            }
            return j < chars.len() && chars[j] == '"';
        }
        false
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i += 2;
            continue;
        }
        if is_string_start(i) {
            i = read_literal(&chars, i).1;
            continue;
        }
        if !ts && chars[i] == '\'' {
            // char literal ('x', '\n') or a lifetime ('a)
            if chars.get(i + 2) == Some(&'\'') {
                i += 3;
                continue;
            }
            if chars.get(i + 1) == Some(&'\\') {
                i += 2;
                while i < chars.len() && chars[i] != '\'' {
                    i += 1;
                }
                i += 1;
                continue;
            }
            i += 1;
            continue;
        }
        let word_start = i == 0 || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_' || chars[i - 1] == '.');
        let rest: String = chars[i..chars.len().min(i + 24)].iter().collect();
        let opener = if ts {
            rest.starts_with("expect(")
        } else {
            ["assert!(", "assert_eq!(", "assert_ne!(", "debug_assert!(", "debug_assert_eq!(", "debug_assert_ne!("]
                .iter()
                .any(|m| rest.starts_with(m))
        };
        if !(word_start && opener) {
            i += 1;
            continue;
        }
        let start = i;
        let mut literals = Vec::new();
        let mut depth = 0i32;
        let mut opened = false;
        loop {
            if i >= chars.len() {
                break;
            }
            if is_string_start(i) {
                let (lit, next) = read_literal(&chars, i);
                literals.push(lit);
                i = next;
                continue;
            }
            match chars[i] {
                '(' | '[' | '{' => {
                    depth += 1;
                    opened = true;
                }
                ')' | ']' | '}' => depth -= 1,
                _ => {}
            }
            i += 1;
            if opened && depth == 0 {
                // TS: follow a `.matcher(...)` chain; Rust: the macro call is the statement.
                let mut j = i;
                if ts && j < chars.len() && chars[j] == '.' {
                    while j < chars.len() && (chars[j] == '.' || chars[j].is_alphanumeric() || chars[j] == '_') {
                        j += 1;
                    }
                    if j < chars.len() && chars[j] == '(' {
                        i = j;
                        continue;
                    }
                }
                break;
            }
        }
        out.push(Assertion { line: line_of(start), text: chars[start..i].iter().collect(), literals });
    }
    out
}

/// A literal that names a URL (`scheme://...`), or a URL prefix handed to a
/// prefix matcher (`starts_with("http")`, `startsWith('https')`).
fn url_assertion(a: &Assertion) -> Option<String> {
    for lit in &a.literals {
        if let Some(pos) = lit.find("://") {
            let scheme = &lit[..pos];
            if !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)) {
                return Some(lit.clone());
            }
        }
        let prefix_matcher = ["starts_with", "startsWith", "toMatch"].iter().any(|m| a.text.contains(m));
        if prefix_matcher && lit.to_ascii_lowercase().starts_with("http") {
            return Some(lit.clone());
        }
    }
    None
}

fn files_under(dir: &std::path::Path, ext: &str, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            files_under(&p, ext, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some(ext) {
            out.push(p);
        }
    }
}

fn url_assertions_in(path: &std::path::Path, ts: bool) -> Vec<String> {
    let src = std::fs::read_to_string(path).expect("read test source");
    assertions(&src, ts)
        .iter()
        .filter_map(|a| url_assertion(a).map(|lit| format!("{}:{}: {:?} in `{}`", path.display(), a.line, lit, a.text)))
        .collect()
}

// spec: mcp-tool-surface/test-fixtures-assert-state-and-source-not-url
#[test]
fn url_assertion_scanner_catches_a_url_or_url_prefix_and_passes_enumerated_checks() {
    let scheme = "https";
    let rust_bad = format!(
        "fn t() {{\n    assert_eq!(r[\"result\"][\"source\"], \"{scheme}://a.invalid/x.m3u8\");\n    assert!(src.starts_with(\"{scheme}\"), \"msg\");\n    assert!(u.starts_with(r#\"{scheme}://\"#));\n}}\n"
    );
    let found: Vec<String> = assertions(&rust_bad, false).iter().filter_map(url_assertion).collect();
    assert_eq!(found, vec![format!("{scheme}://a.invalid/x.m3u8"), scheme.to_string(), format!("{scheme}://")]);

    let ts_bad = format!("it('x', () => {{\n  expect(body.source).toBe('{scheme}://a.invalid/x')\n  expect(s).toMatch(/^h/)\n  expect(url.startsWith(`{scheme}`)).toBe(true)\n}})\n");
    let found: Vec<String> = assertions(&ts_bad, true).iter().filter_map(url_assertion).collect();
    assert_eq!(found, vec![format!("{scheme}://a.invalid/x"), scheme.to_string()]);

    // Enumerated checks, a `"://"` absence check, a URL outside any assertion,
    // and a URL-looking string inside a comment are all clean.
    let clean = format!(
        "// assert_eq!(x, \"{scheme}://c\");\nlet u = \"{scheme}://fixture\";\nassert!(SOURCES.contains(&s), \"source {{s:?}}\");\nassert!(!s.contains(\"://\"));\nassert_eq!(body[\"result\"][\"source\"], \"tier1\");\nlet c = 'a'; fn f<'a>(x: &'a str) {{}}\n"
    );
    assert!(assertions(&clean, false).iter().all(|a| url_assertion(a).is_none()), "{clean}");
    assert_eq!(assertions(&clean, false).len(), 3);
}

// spec: mcp-tool-surface/test-fixtures-assert-state-and-source-not-url
#[test]
fn no_now_playing_test_asserts_a_url_prefix_or_a_specific_url() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let crates = manifest.parent().expect("crates dir");
    let repo = crates.parent().expect("repo root");

    let mut rust = Vec::new();
    for entry in std::fs::read_dir(crates).expect("read crates").flatten() {
        files_under(&entry.path().join("tests"), "rs", &mut rust);
    }
    let rust: Vec<_> = rust
        .into_iter()
        .filter(|p| std::fs::read_to_string(p).map(|s| s.contains("now_playing")).unwrap_or(false))
        .collect();
    assert!(
        rust.iter().any(|p| p.ends_with("playback_now_playing_spotify.rs")),
        "scan found no now_playing tests: {rust:?}"
    );

    let mut ts = Vec::new();
    files_under(&repo.join("resolver/tests/contract"), "ts", &mut ts);
    assert!(!ts.is_empty(), "resolver contract suite not found");

    // A lexer that lost its place would see no assertions and pass vacuously.
    let count = |ps: &[std::path::PathBuf], ts: bool| -> usize {
        ps.iter().map(|p| assertions(&std::fs::read_to_string(p).unwrap(), ts).len()).sum()
    };
    assert!(count(&rust, false) >= 200, "too few Rust assertions scanned: {}", count(&rust, false));
    assert!(count(&ts, true) >= 15, "too few resolver contract assertions scanned: {}", count(&ts, true));

    let mut offenders = Vec::new();
    for p in &rust {
        offenders.extend(url_assertions_in(p, false));
    }
    for p in &ts {
        offenders.extend(url_assertions_in(p, true));
    }
    assert!(offenders.is_empty(), "tests assert URLs; assert state/source enumerated values instead:\n{}", offenders.join("\n"));
}
