//! Source-scan guards for the content-resolution boundary: every
//! content-access detail (MediaSelector, RSS, CDP) lives in the resolver,
//! and the orchestrator never posts a `content_ref` to the resolver's
//! debug-only `/resolve` side door.

use std::fs;
use std::path::{Path, PathBuf};

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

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

/// Lines under `src/` containing any of `needles` (case-sensitive, like the
/// spec's `git grep`), as `path:line: text`.
fn src_matches(needles: &[&str]) -> Vec<String> {
    let mut files = Vec::new();
    rust_sources(&crate_dir().join("src"), &mut files);
    assert!(files.len() > 10, "source scan found too few files: {files:?}");
    let mut hits = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).expect("read source");
        for (n, line) in text.lines().enumerate() {
            if needles.iter().any(|needle| line.contains(needle)) {
                hits.push(format!("{}:{}: {}", file.display(), n + 1, line.trim()));
            }
        }
    }
    hits
}

// spec: content-resolution-service/orchestrator-has-no-mediaselector-rss-or-cdp-code
#[test]
fn orchestrator_src_has_no_mediaselector_rss_or_cdp_code_and_no_xml_crates() {
    let hits = src_matches(&["mediaselector", "MediaSelectorResponse", "tier1_rss", "tier3_browser"]);
    assert!(hits.is_empty(), "content-access code in orchestrator src: {hits:#?}");

    let manifest: toml::Value = toml::from_str(
        &fs::read_to_string(crate_dir().join("Cargo.toml")).expect("read Cargo.toml"),
    )
    .expect("parse Cargo.toml");
    let deps = manifest["dependencies"].as_table().expect("[dependencies] table");
    let xml_or_rss = [
        "quick-xml", "roxmltree", "xml-rs", "xmltree", "xml5ever", "minidom", "serde-xml-rs",
        "rss", "atom_syndication", "feed-rs",
    ];
    let found: Vec<&String> = deps.keys().filter(|k| xml_or_rss.contains(&k.as_str())).collect();
    assert!(found.is_empty(), "orchestrator depends on XML/RSS crates: {found:?}");
}

// spec: content-resolution-service/orchestrator-never-posts-a-content-ref-to-resolve
#[test]
fn orchestrator_src_never_posts_a_content_ref_to_resolve() {
    let resolve_paths = src_matches(&["\"/resolve\"", "}/resolve\""]);
    assert!(resolve_paths.is_empty(), "orchestrator src references /resolve: {resolve_paths:#?}");

    let content_refs = src_matches(&["content_ref"]);
    assert!(content_refs.is_empty(), "orchestrator src builds a content_ref: {content_refs:#?}");
}
