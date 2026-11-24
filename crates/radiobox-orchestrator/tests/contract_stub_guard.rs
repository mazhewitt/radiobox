//! Guard: every `/play/chosen` stub in the orchestrator's tests replays a
//! resolver contract fixture instead of a hand-typed body.

use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == "target") {
                continue;
            }
            rust_files(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

/// The identifier at the start of `expr` (after an optional path prefix).
fn leading_call(expr: &str) -> Option<&str> {
    let ident_end = expr
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':'))
        .unwrap_or(expr.len());
    let ident = &expr[..ident_end];
    (!ident.is_empty()).then(|| ident.rsplit("::").next().unwrap())
}

/// True when the text from `def` up to the next item boundary builds its
/// value from a contract fixture.
fn definition_uses_contract(def: &str) -> bool {
    let body_end = def[1..]
        .find("\n    fn ")
        .or_else(|| def[1..].find("\nfn "))
        .or_else(|| def[1..].find(";\n"))
        .map(|i| i + 1)
        .unwrap_or(def.len());
    def[..body_end].contains("contract(")
}

/// Whether the body expression `expr` (an argument of `set_body_json`)
/// is built from a contract: a direct `contract(...)` call, a helper `fn`
/// in the same file built from one, or a `let` binding built from one.
fn body_is_contract_built(src: &str, before: &str, expr: &str) -> bool {
    let Some(name) = leading_call(expr) else {
        return false;
    };
    if name == "contract" {
        return true;
    }
    if name == "json" || name == "serde_json" {
        return false;
    }
    if let Some(i) = src.find(&format!("fn {name}(")) {
        return definition_uses_contract(&src[i..]);
    }
    for pat in [format!("let {name} ="), format!("let mut {name} =")] {
        if let Some(i) = before.rfind(&pat) {
            return definition_uses_contract(&before[i..]);
        }
    }
    false
}

/// Index of the bracket closing the one opened at `src[open]`, skipping
/// string literals. `None` when it is never closed.
fn matching_close(src: &str, open: usize) -> Option<usize> {
    let b = src.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    let mut in_str = false;
    while i < b.len() {
        let c = b[i];
        if in_str {
            match c {
                b'\\' => i += 1,
                b'"' => in_str = false,
                _ => {}
            }
        } else {
            match c {
                b'"' => in_str = true,
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

/// Whether a handler / match-arm / loop body that answers `/play/chosen`
/// builds its response from a contract fixture: it names a contract
/// (`contract(...)` or a `"play-chosen/..."` case passed to a loader) or
/// every `Json(...)` / `set_body_json(...)` in it is contract-built, and it
/// types no inline JSON object.
fn block_uses_contract(src: &str, before: &str, block: &str) -> bool {
    if block.contains("json!({") {
        return false;
    }
    if block.contains("contract(") || block.contains("\"play-chosen/") {
        return true;
    }
    let mut bodies = 0;
    for call in ["Json(", "set_body_json("] {
        let mut from = 0;
        while let Some(rel) = block[from..].find(call) {
            let at = from + rel;
            // `Json(` also matches the tail of `set_body_json(`; the
            // extractor `Json(body): Json<Value>` is not a response.
            let is_tail = call == "Json(" && block[..at].ends_with("set_body_");
            let expr = block[at + call.len()..].trim_start();
            let is_extractor = block[at..].starts_with("Json(")
                && block[at + call.len()..].find(')').is_some_and(|j| {
                    block[at + call.len() + j + 1..]
                        .trim_start()
                        .starts_with(':')
                });
            if !is_tail && !is_extractor {
                bodies += 1;
                if !body_is_contract_built(src, before, expr) {
                    return false;
                }
            }
            from = at + call.len();
        }
    }
    bodies > 0
}

/// The text of the `for <x> in [...] { ... }` loop whose array literal
/// contains `pos`, if any.
fn enclosing_for_loop(src: &str, pos: usize) -> Option<&str> {
    let open = src[..pos].rfind('[')?;
    let head = src[..open].trim_end();
    let line_start = head.rfind('\n').map_or(0, |i| i + 1);
    let line = head[line_start..].trim_start();
    if !(line.starts_with("for ") && line.ends_with(" in")) {
        return None;
    }
    let close = matching_close(src, open)?;
    if close < pos {
        return None;
    }
    let body_open = close + src[close..].find('{')?;
    let body_close = matching_close(src, body_open)?;
    Some(&src[line_start..=body_close])
}

/// Returns `file:line` for each `/play/chosen` stub — a wiremock
/// `path("/play/chosen")` Mock, an axum `.route("/play/chosen", ...)`, a
/// `"/play/chosen" =>` match arm, or a `for route in [.., "/play/chosen", ..]`
/// loop — whose response body is not built from a contract fixture.
fn offending_play_chosen_stubs(file: &str, src: &str) -> Vec<String> {
    let lit = "\"/play/chosen\"";
    let call = "set_body_json(";
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = src[from..].find(lit) {
        let start = from + rel;
        from = start + lit.len();
        let before = &src[..start];
        let lead = before.trim_end();
        let after = src[from..].trim_start();
        let bad = if lead.ends_with("path(") {
            let rest = &src[start..];
            let block = &rest[..rest.find(".mount(").unwrap_or(rest.len())];
            match block.find(call) {
                Some(i) => {
                    let expr = block[i + call.len()..].trim_start();
                    !body_is_contract_built(src, before, expr)
                }
                None => block.contains("set_body_string(") || block.contains("set_body_raw("),
            }
        } else if lead.ends_with(".route(") {
            let open = lead.len() - 1;
            let close = matching_close(src, open).unwrap_or(src.len() - 1);
            !block_uses_contract(src, before, &src[open..=close])
        } else if after.starts_with("=>") {
            let arm = &after[2..];
            let arm = &arm[..arm.find("=>").unwrap_or(arm.len())];
            !block_uses_contract(src, before, arm)
        } else if let Some(body) = enclosing_for_loop(src, start) {
            !block_uses_contract(src, before, body)
        } else {
            false
        };
        if bad {
            out.push(format!("{file}:{}", before.matches('\n').count() + 1));
        }
    }
    out
}

// spec: content-resolution-service/the-orchestrator-s-stubs-replay-the-resolver-s-own-bodies
#[test]
fn every_play_chosen_stub_is_built_from_a_contract_fixture() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    rust_files(crates, &mut files);
    let me = Path::new(file!()).file_name().unwrap();
    let mut offenders = Vec::new();
    for f in files {
        if f.file_name() == Some(me) {
            continue;
        }
        let src = std::fs::read_to_string(&f).unwrap();
        offenders.extend(offending_play_chosen_stubs(&f.display().to_string(), &src));
    }
    assert!(
        offenders.is_empty(),
        "{offenders:?}: /play/chosen stub not built from a contract — use \
         resolve::contracts::contract(\"play-chosen/...\")"
    );
}

#[test]
fn the_scanner_flags_a_hand_typed_body_and_accepts_a_contract_body() {
    let bad = "Mock::given(method(\"POST\"))\n.and(path(\"/play/chosen\"))\n\
               .respond_with(ResponseTemplate::new(200).set_body_json(json!({\"state\":\"playing\"})))\n.mount(&m)";
    assert_eq!(
        offending_play_chosen_stubs("x.rs", bad),
        vec!["x.rs:2".to_string()]
    );
    let good = "Mock::given(method(\"POST\"))\n.and(path(\"/play/chosen\"))\n\
                .respond_with(ResponseTemplate::new(200).set_body_json(contract(\"play-chosen/tier1-by-pid\")))\n.mount(&m)";
    assert!(offending_play_chosen_stubs("x.rs", good).is_empty());
}

#[test]
fn the_scanner_flags_an_axum_route_with_a_hand_typed_body() {
    let bad = "let r = Router::new()\n.route(\n    \"/play/chosen\",\n    post(move |Json(body): Json<Value>| async move {\n        record(\"/play/chosen\");\n        Json(json!({\"state\":\"playing\",\"title\": body[\"title\"]}))\n    }),\n)\n.route(\"/state\", get(|| async { Json(json!({\"state\":\"idle\"})) }));";
    assert_eq!(
        offending_play_chosen_stubs("x.rs", bad),
        vec!["x.rs:3".to_string()]
    );
    let good = "let r = Router::new()\n.route(\n    \"/play/chosen\",\n    post(move |Json(body): Json<Value>| async move {\n        Json(contract(\"play-chosen/tier1-by-pid\").with_field(\"title\", body[\"title\"].clone()))\n    }),\n)\n.route(\"/state\", get(|| async { Json(json!({\"state\":\"idle\"})) }));";
    assert!(offending_play_chosen_stubs("x.rs", good).is_empty());
    let via_loader = ".route(\n\"/play/chosen\",\npost(route(\"/play/chosen\", \"play-chosen/tier1-by-pid\", seen.clone())),\n)";
    assert!(offending_play_chosen_stubs("x.rs", via_loader).is_empty());
}

#[test]
fn the_scanner_flags_a_match_arm_and_a_route_loop_with_a_hand_typed_body() {
    let bad_arm = "match path {\n\"/play\" => contract(\"play/tier1\"),\n\"/play/chosen\" => json!({\"state\":\"playing\"}),\n_ => Value::Null,\n}";
    assert_eq!(
        offending_play_chosen_stubs("x.rs", bad_arm),
        vec!["x.rs:3".to_string()]
    );
    let good_arm = "match path {\n\"/play/chosen\" => contract(\"play-chosen/tier1-by-pid\")\n.with_field(\"title\", json!(\"In Our Time\")),\n_ => Value::Null,\n}";
    assert!(offending_play_chosen_stubs("x.rs", good_arm).is_empty());
    let bad_loop = "for route in [\"/play/chosen\", \"/play\"] {\nMock::given(method(\"POST\")).and(path(route))\n.respond_with(ResponseTemplate::new(200).set_body_json(json!({\"state\":\"playing\"})))\n.mount(&m).await;\n}";
    assert_eq!(
        offending_play_chosen_stubs("x.rs", bad_loop),
        vec!["x.rs:1".to_string()]
    );
    let good_loop = "for route in [\"/play/chosen\", \"/play\"] {\napp = app.route(route, post(|| async { Json(contract(\"play-chosen/tier1-by-pid\")) }));\n}";
    assert!(offending_play_chosen_stubs("x.rs", good_loop).is_empty());
    let not_a_stub = "assert!(paths.contains(&\"/play/chosen\"));\nlet plays = received(&r, \"/play/chosen\").await;";
    assert!(offending_play_chosen_stubs("x.rs", not_a_stub).is_empty());
}
