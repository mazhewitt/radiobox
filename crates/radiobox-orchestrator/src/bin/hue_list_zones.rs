//! `radiobox-hue-zones` — print a paste-ready `lights.yaml` zone skeleton
//! for every room/zone the Hue Bridge currently exposes.
//!
//! Reads the app_key + bridge IP from the JSON the pairing tool writes
//! (`./hue-app-key.json` by default, or `--app-key-file <path>`), queries
//! `/clip/v2/resource/room` and `/zone`, and emits one YAML zone block per
//! group with a lowercase canonical `name`, an empty `aliases` list, the
//! `hue` backend, and the bridge-side `hue_name`. Surfaced as
//! `make list-hue-zones`.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::Parser;
use serde::Deserialize;
use serde_json::Value;

#[derive(Parser, Debug)]
#[command(
    name = "radiobox-hue-zones",
    about = "Print a lights.yaml zone skeleton for every Hue room/zone on the bridge"
)]
struct Args {
    /// Path to the app_key JSON written by `make pair-hue`
    /// (`{"app_key": "...", "bridge_ip": "..."}`).
    #[arg(long, default_value = "./hue-app-key.json")]
    app_key_file: PathBuf,
}

#[derive(Deserialize)]
struct AppKeyFile {
    app_key: String,
    bridge_ip: String,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let raw = fs::read_to_string(&args.app_key_file).with_context(|| {
        format!(
            "read app_key file {} — run `make pair-hue` first",
            args.app_key_file.display()
        )
    })?;
    let key: AppKeyFile = serde_json::from_str(&raw)
        .with_context(|| format!("parse app_key file {}", args.app_key_file.display()))?;

    let rows = fetch_groups(&key.bridge_ip, &key.app_key)?;
    if rows.is_empty() {
        eprintln!(
            "no rooms/zones returned by the bridge at {} — create them in the Hue app first",
            key.bridge_ip
        );
        return Ok(());
    }

    eprintln!(
        "# {} Hue group(s) on bridge {} — paste the block(s) you want under `zones:` in lights.yaml",
        rows.len(),
        key.bridge_ip
    );
    println!("zones:");
    for (name, kind) in rows {
        // Canonical name: lowercase the bridge name so confirmations speak
        // a clean spoken form; the operator can edit it.
        let canonical = name.to_lowercase();
        println!("  - name: {canonical}");
        println!("    aliases: []");
        println!("    backend: hue");
        println!("    hue_name: {name}   # bridge {kind}");
    }
    Ok(())
}

/// Query room + zone resources and return `(bridge_name, kind)` for each
/// group that carries a `grouped_light` service, sorted by name.
fn fetch_groups(bridge_ip: &str, app_key: &str) -> Result<Vec<(String, String)>> {
    let http = reqwest::blocking::Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(8))
        .build()
        .context("build blocking reqwest client for hue")?;

    let mut rows: Vec<(String, String)> = Vec::new();
    for kind in ["room", "zone"] {
        let url = format!("https://{bridge_ip}/clip/v2/resource/{kind}");
        let body: Value = http
            .get(&url)
            .header("hue-application-key", app_key)
            .send()
            .with_context(|| format!("GET {url}"))?
            .error_for_status()
            .with_context(|| format!("GET {url} returned error status"))?
            .json()
            .with_context(|| format!("parse {url} body"))?;
        let Some(data) = body.get("data").and_then(Value::as_array) else {
            continue;
        };
        for entry in data {
            let name = entry
                .get("metadata")
                .and_then(|m| m.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if name.is_empty() {
                continue;
            }
            let has_grouped_light = entry
                .get("services")
                .and_then(Value::as_array)
                .map(|services| {
                    services.iter().any(|svc| {
                        svc.get("rtype").and_then(Value::as_str) == Some("grouped_light")
                    })
                })
                .unwrap_or(false);
            if has_grouped_light {
                rows.push((name, kind.to_string()));
            }
        }
    }
    rows.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    Ok(rows)
}
