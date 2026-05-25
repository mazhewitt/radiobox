//! One-shot Hue Bridge pairing tool.
//!
//! Three operating modes:
//! 1. Fresh pair (default) — discover bridge via nupnp (or accept
//!    `--bridge <ip>`), prompt user to press the link button, poll
//!    `POST /api` until the bridge confirms.
//! 2. Import from prior node-persist store (`--import-existing <path>`)
//!    — read the `bridge-user` value the prior `shelly-hue-control` Node
//!    service persisted, skip the link-button flow. The path is the
//!    `bridge_store.cfg/` directory or a single file containing the key.
//! 3. Paste-in shortcut (`--app-key <value>`) — write a known app_key
//!    string to the output file directly.
//!
//! On success in any mode, queries the bridge for rooms + zones and
//! prints a `name → id (room|zone)` table to stderr so the user can
//! pick names for the lights.yaml.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use clap::Parser;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const POLL_INTERVAL: Duration = Duration::from_secs(1);
const LINK_TIMEOUT: Duration = Duration::from_secs(30);
const DEVICETYPE: &str = "radiobox#orchestrator";

#[derive(Parser, Debug)]
#[command(
    name = "radiobox-hue-pair",
    about = "Pair the Hue Bridge and persist the app_key for the radiobox orchestrator"
)]
struct Args {
    /// Bridge IP (e.g. 192.168.2.67). If absent, discover via Hue's
    /// nupnp service at https://discovery.meethue.com/.
    #[arg(long)]
    bridge: Option<String>,

    /// Output JSON path. Defaults to `./hue-app-key.json`; scp this to
    /// the orchestrator host at the path named by
    /// `RADIOBOX_HUE_APP_KEY_PATH`.
    #[arg(long, default_value = "./hue-app-key.json")]
    out: PathBuf,

    /// Reuse an existing app_key from a `node-persist` directory written
    /// by the prior `shelly-hue-control` Node service. The path may be
    /// either the directory itself (we look for `bridge-user` inside) or
    /// the `bridge-user` file directly.
    #[arg(long)]
    import_existing: Option<PathBuf>,

    /// Paste-in shortcut — supply a known app_key string directly.
    /// Mutually exclusive with --import-existing.
    #[arg(long)]
    app_key: Option<String>,
}

fn main() -> Result<()> {
    let args = Args::parse();
    if args.import_existing.is_some() && args.app_key.is_some() {
        bail!("--import-existing and --app-key are mutually exclusive");
    }

    // Bridge IP resolution depends on the mode:
    // - `--import-existing` may carry its own IP; resolve LAST so the
    //   file wins without a wasted nupnp call.
    // - `--app-key` and the fresh-pair path both need the IP upfront.
    let (bridge_ip, app_key) = if let Some(value) = args.app_key.as_deref() {
        let ip = resolve_bridge_ip(args.bridge.as_deref())?;
        eprintln!("using --app-key value directly (skipping link-button flow)");
        (ip, value.trim().to_string())
    } else if let Some(path) = args.import_existing.as_deref() {
        let imported = import_from_disk(path)?;
        let ip = match (args.bridge.as_deref(), imported.bridge_ip.as_deref()) {
            (Some(cli), _) => cli.to_string(),
            (None, Some(file)) => file.to_string(),
            (None, None) => resolve_bridge_ip(None)?,
        };
        eprintln!(
            "imported app_key from {} (skipping link-button flow)",
            path.display()
        );
        (ip, imported.app_key)
    } else {
        let ip = resolve_bridge_ip(args.bridge.as_deref())?;
        let key = pair_via_link_button(&ip)?;
        (ip, key)
    };
    eprintln!("hue bridge: {bridge_ip}");

    if app_key.is_empty() {
        bail!("recovered app_key is empty — refusing to write");
    }

    write_app_key_file(&args.out, &app_key, &bridge_ip)?;
    eprintln!("wrote {}", args.out.display());

    print_groups_table(&bridge_ip, &app_key).unwrap_or_else(|err| {
        eprintln!(
            "warning: failed to query bridge rooms/zones for the name table: {err} \
             (run the orchestrator and consult the log instead)"
        );
    });

    Ok(())
}

fn resolve_bridge_ip(explicit: Option<&str>) -> Result<String> {
    if let Some(ip) = explicit {
        return Ok(ip.to_string());
    }
    eprintln!("discovering bridge via https://discovery.meethue.com/ ...");
    let resp: Vec<NupnpEntry> = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?
        .get("https://discovery.meethue.com/")
        .send()?
        .error_for_status()?
        .json()?;
    let first = resp
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("no bridge returned by nupnp — supply --bridge <ip>"))?;
    Ok(first.internal_ipaddress)
}

#[derive(Deserialize)]
struct NupnpEntry {
    #[serde(rename = "internalipaddress")]
    internal_ipaddress: String,
}

fn pair_via_link_button(bridge_ip: &str) -> Result<String> {
    eprintln!(
        "\n→ Press the round button on top of the Hue Bridge NOW (you have {} seconds)\n",
        LINK_TIMEOUT.as_secs()
    );
    let http = hue_client()?;
    let started = Instant::now();
    let url = format!("https://{bridge_ip}/api");
    let mut last_err: Option<String> = None;
    while started.elapsed() < LINK_TIMEOUT {
        let remaining = LINK_TIMEOUT
            .checked_sub(started.elapsed())
            .unwrap_or_default();
        eprint!("  waiting (~{}s left) ... \r", remaining.as_secs());
        let _ = std::io::Write::flush(&mut std::io::stderr());

        let body: Value = match http
            .post(&url)
            .json(&json!({ "devicetype": DEVICETYPE }))
            .send()
        {
            Ok(resp) => resp.json().unwrap_or_else(|_| Value::Null),
            Err(err) => {
                last_err = Some(err.to_string());
                std::thread::sleep(POLL_INTERVAL);
                continue;
            }
        };

        if let Some(arr) = body.as_array() {
            if let Some(first) = arr.first() {
                if let Some(success) = first.get("success") {
                    if let Some(username) = success.get("username").and_then(Value::as_str) {
                        eprintln!("\nlink button pressed — app_key minted");
                        return Ok(username.to_string());
                    }
                }
                if let Some(error) = first.get("error") {
                    last_err = error
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .or_else(|| Some(error.to_string()));
                }
            }
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    bail!(
        "timed out after {}s waiting for link button (last bridge response: {}). \
         Press the link button on top of the bridge and re-run.",
        LINK_TIMEOUT.as_secs(),
        last_err.as_deref().unwrap_or("none"),
    );
}

/// What an `--import-existing` source yielded.
#[derive(Debug)]
struct Imported {
    app_key: String,
    /// Some shapes (e.g. `rusty_hue_controller`'s `bridge_info.json`)
    /// carry the bridge IP alongside the key — when present we prefer
    /// that over `--bridge` / nupnp.
    bridge_ip: Option<String>,
}

/// Read an existing app_key from a prior Hue-pairing service's on-disk
/// state. Two shapes are supported:
///
/// 1. **`rusty_hue_controller`** (Rust, the service that paired this
///    household's bridge):
///    `{"ip_addr": "192.168.2.67", "client_token": "<app_key>"}`.
///    Yields both the bridge IP and the key.
/// 2. **`shelly-hue-control` (node-persist)**: a per-key file or
///    directory containing `bridge-user`, with body either
///    `{"key":"bridge-user","value":"<app_key>"}` or a raw string.
///    Yields the key only.
fn import_from_disk(path: &Path) -> Result<Imported> {
    // Directory: look for the rusty_hue file first (the deployed shape),
    // then fall back to the node-persist `bridge-user` file.
    let target = if path.is_dir() {
        let rh = path.join("bridge_info.json");
        let np = path.join("bridge-user");
        if rh.exists() {
            rh
        } else if np.exists() {
            np
        } else {
            bail!(
                "no `bridge_info.json` (rusty_hue) or `bridge-user` (node-persist) in {} — point --import-existing at the file directly",
                path.display()
            );
        }
    } else if path.exists() {
        path.to_path_buf()
    } else {
        bail!("--import-existing path does not exist: {}", path.display());
    };

    let raw = fs::read_to_string(&target)
        .with_context(|| format!("read {}", target.display()))?;

    // Try JSON envelopes first.
    if let Ok(value) = serde_json::from_str::<Value>(&raw) {
        // rusty_hue_controller: {"ip_addr": "...", "client_token": "..."}
        if let (Some(ip), Some(key)) = (
            value.get("ip_addr").and_then(Value::as_str),
            value.get("client_token").and_then(Value::as_str),
        ) {
            return Ok(Imported {
                app_key: key.trim().to_string(),
                bridge_ip: Some(ip.trim().to_string()),
            });
        }
        // node-persist envelope: {"key":"bridge-user","value":"<app_key>"}
        if let Some(v) = value.get("value").and_then(Value::as_str) {
            return Ok(Imported {
                app_key: v.trim().to_string(),
                bridge_ip: None,
            });
        }
    }
    // Raw string (legacy node-persist sometimes stores bare).
    Ok(Imported {
        app_key: raw.trim().trim_matches('"').to_string(),
        bridge_ip: None,
    })
}

#[derive(Serialize)]
struct AppKeyFile<'a> {
    app_key: &'a str,
    bridge_ip: &'a str,
}

fn write_app_key_file(out: &Path, app_key: &str, bridge_ip: &str) -> Result<()> {
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .with_context(|| format!("create parent dir {}", parent.display()))?;
            // Best-effort 0750 on parent. Some operators run as their own
            // user; failing to chmod a pre-existing system dir we don't
            // own is logged and ignored.
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o750));
        }
    }
    let payload = serde_json::to_string_pretty(&AppKeyFile {
        app_key,
        bridge_ip,
    })?;
    fs::write(out, payload).with_context(|| format!("write {}", out.display()))?;
    fs::set_permissions(out, fs::Permissions::from_mode(0o640))
        .with_context(|| format!("chmod 0640 {}", out.display()))?;
    Ok(())
}

fn print_groups_table(bridge_ip: &str, app_key: &str) -> Result<()> {
    let http = hue_client()?;
    let mut rows: Vec<(String, String, String)> = Vec::new();
    for kind in ["room", "zone"] {
        let url = format!("https://{bridge_ip}/clip/v2/resource/{kind}");
        let body: Value = http
            .get(&url)
            .header("hue-application-key", app_key)
            .send()?
            .error_for_status()?
            .json()?;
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
            let gl_id = entry
                .get("services")
                .and_then(Value::as_array)
                .and_then(|services| {
                    services.iter().find_map(|svc| {
                        if svc.get("rtype").and_then(Value::as_str) == Some("grouped_light") {
                            svc.get("rid").and_then(Value::as_str).map(str::to_string)
                        } else {
                            None
                        }
                    })
                })
                .unwrap_or_else(|| "—".to_string());
            rows.push((name, gl_id, kind.to_string()));
        }
    }
    rows.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    eprintln!("\nBridge groups (put one of these names in lights.yaml under `hue_name:`):");
    eprintln!("{:<30} {:<40} {}", "name", "grouped_light id", "kind");
    eprintln!("{:-<30} {:-<40} {:-<6}", "", "", "");
    for (name, id, kind) in rows {
        eprintln!("{:<30} {:<40} {}", name, id, kind);
    }
    Ok(())
}

fn hue_client() -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(8))
        .build()
        .context("build blocking reqwest client for hue")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn import_node_persist_envelope_yields_key_only() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(b"{\"key\":\"bridge-user\",\"value\":\"abc123\"}")
            .unwrap();
        let im = import_from_disk(f.path()).unwrap();
        assert_eq!(im.app_key, "abc123");
        assert!(im.bridge_ip.is_none());
    }

    #[test]
    fn import_rusty_hue_envelope_yields_key_and_bridge_ip() {
        // Shape recovered from `mazhewitt@pi3:rusty_hue:/app/bridge_info.json`.
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(b"{\"ip_addr\":\"192.168.2.67\",\"client_token\":\"rh-app-key\"}")
            .unwrap();
        let im = import_from_disk(f.path()).unwrap();
        assert_eq!(im.app_key, "rh-app-key");
        assert_eq!(im.bridge_ip.as_deref(), Some("192.168.2.67"));
    }

    #[test]
    fn import_raw_string_file_yields_key_only() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(b"\"xyz789\"").unwrap();
        let im = import_from_disk(f.path()).unwrap();
        assert_eq!(im.app_key, "xyz789");
        assert!(im.bridge_ip.is_none());
    }

    #[test]
    fn import_from_directory_prefers_rusty_hue_shape() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("bridge_info.json"),
            b"{\"ip_addr\":\"10.0.0.1\",\"client_token\":\"rh\"}",
        )
        .unwrap();
        let im = import_from_disk(dir.path()).unwrap();
        assert_eq!(im.app_key, "rh");
        assert_eq!(im.bridge_ip.as_deref(), Some("10.0.0.1"));
    }

    #[test]
    fn import_from_directory_falls_back_to_node_persist_bridge_user() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("bridge-user"), b"{\"value\":\"dirkey\"}").unwrap();
        let im = import_from_disk(dir.path()).unwrap();
        assert_eq!(im.app_key, "dirkey");
        assert!(im.bridge_ip.is_none());
    }

    #[test]
    fn import_missing_path_errors() {
        let err = import_from_disk(Path::new("/does/not/exist/anywhere")).unwrap_err();
        assert!(err.to_string().contains("does not exist"));
    }

    #[test]
    fn write_app_key_file_sets_0640() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("hue-app-key.json");
        write_app_key_file(&out, "abc", "192.168.2.67").unwrap();
        let perm = std::fs::metadata(&out).unwrap().permissions().mode();
        assert_eq!(perm & 0o777, 0o640);
        let content = std::fs::read_to_string(&out).unwrap();
        assert!(content.contains("abc"));
        assert!(content.contains("192.168.2.67"));
    }
}
