//! Source-layout guard: the orchestrator holds no resolution-tier code and
//! reaches the resolver only through the HTTP client under `src/resolve/`,
//! on the canonical `/resolve/candidates`, `/resolve/chosen`, `/play` and
//! `/play/chosen` routes — never the legacy `${RESOLVER_URL}/resolve`.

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

fn all_sources() -> Vec<(PathBuf, String)> {
    let mut paths = Vec::new();
    rust_sources(Path::new(SRC), &mut paths);
    assert!(!paths.is_empty(), "no Rust sources found under {SRC}");
    paths
        .into_iter()
        .map(|p| {
            let src = std::fs::read_to_string(&p).expect("read source");
            (p, src)
        })
        .collect()
}

/// The URL format strings the resolver client builds on `resolver_base(cfg)`.
const CANONICAL_ROUTES: &[&str] = &[
    "\"{}/resolve/candidates\"",
    "\"{}/resolve/chosen\"",
    "\"{}/play\"",
    "\"{}/play/chosen\"",
];

// spec: content-resolution/orchestrator-has-no-resolution-tier-code
#[test]
fn orchestrator_has_no_tier_files_and_resolves_only_via_canonical_routes() {
    let sources = all_sources();

    for (path, _) in &sources {
        let name = path.file_name().unwrap().to_string_lossy();
        for forbidden in ["tier1_rss.rs", "tier2_api.rs", "tier3_browser.rs"] {
            assert_ne!(name, forbidden, "resolution-tier file present: {}", path.display());
        }
    }

    let resolve_dir = Path::new(SRC).join("resolve");
    for route in CANONICAL_ROUTES {
        let users: Vec<&PathBuf> =
            sources.iter().filter(|(_, s)| s.contains(route)).map(|(p, _)| p).collect();
        assert!(!users.is_empty(), "no resolver client builds {route}");
        for p in users {
            assert!(
                p.starts_with(&resolve_dir),
                "{route} built outside src/resolve/: {}",
                p.display()
            );
        }
    }

    for (path, src) in &sources {
        for legacy in ["\"{}/resolve\"", "}/resolve\""] {
            assert!(
                !src.contains(legacy),
                "{} targets the legacy ${{RESOLVER_URL}}/resolve ({legacy})",
                path.display()
            );
        }
    }
}
