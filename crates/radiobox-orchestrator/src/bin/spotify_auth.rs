//! One-shot Spotify OAuth bootstrap (PKCE Authorization Code flow).
//!
//! Run from the workspace root:
//! ```
//! CLIENT_ID=<spotify-app-client-id> cargo run -p radiobox-orchestrator --bin spotify-auth
//! ```
//!
//! Writes `./spotify-token.json` (or `--out <path>`). Then scp the file to the
//! Pi at `/var/lib/radiobox/spotify/spotify-token.json` (`--pi-host <user@host>` does
//! this inline).

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use clap::Parser;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const REDIRECT_URI: &str = "http://127.0.0.1:8888/callback";
const SCOPES: &str = "user-read-playback-state user-modify-playback-state user-read-currently-playing";

#[derive(Parser, Debug)]
#[command(
    name = "spotify-auth",
    about = "One-shot Spotify OAuth bootstrap (PKCE) — produces spotify-token.json"
)]
struct Args {
    /// Spotify app client_id. Falls back to $CLIENT_ID or $RADIOBOX_SPOTIFY_CLIENT_ID.
    #[arg(long)]
    client_id: Option<String>,

    /// Output path for the persisted token JSON.
    #[arg(long, default_value = "./spotify-token.json")]
    out: PathBuf,

    /// If set, scp the resulting token file to <user@host>:/var/lib/radiobox/spotify/spotify-token.json.
    #[arg(long)]
    pi_host: Option<String>,

    /// Skip the browser-open step (print the URL only). Useful in headless envs.
    #[arg(long)]
    no_open: bool,
}

#[derive(Serialize, Deserialize, Debug)]
struct PersistedToken {
    refresh_token: String,
    client_id: String,
    obtained_at: u64,
    scopes: String,
}

#[derive(Deserialize)]
struct TokenResponse {
    #[allow(dead_code)]
    access_token: String,
    refresh_token: Option<String>,
    #[allow(dead_code)]
    expires_in: u64,
    #[allow(dead_code)]
    token_type: String,
    scope: Option<String>,
}

fn main() -> Result<()> {
    let args = Args::parse();

    let client_id = args
        .client_id
        .or_else(|| std::env::var("CLIENT_ID").ok())
        .or_else(|| std::env::var("RADIOBOX_SPOTIFY_CLIENT_ID").ok())
        .ok_or_else(|| {
            anyhow!("client_id missing — pass --client-id, or set CLIENT_ID / RADIOBOX_SPOTIFY_CLIENT_ID")
        })?;

    let (verifier, challenge) = generate_pkce();
    let state = random_state();

    let auth_url = build_auth_url(&client_id, &challenge, &state);

    println!("→ Opening browser to authorise the kitchen Spotify account.");
    println!("  If it doesn't open, paste this URL into a browser signed into the kitchen account:");
    println!("\n  {}\n", auth_url);

    if !args.no_open {
        let _ = open_in_browser(&auth_url);
    }

    let (code, returned_state) = run_callback_listener()?;
    if returned_state != state {
        bail!("OAuth state mismatch — possible CSRF; aborting");
    }
    println!("✓ Received auth code");

    let tok = exchange_code(&client_id, &code, &verifier)?;
    let refresh_token = tok
        .refresh_token
        .ok_or_else(|| anyhow!("Spotify response missing refresh_token"))?;

    let persisted = PersistedToken {
        refresh_token,
        client_id: client_id.clone(),
        obtained_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        scopes: tok.scope.unwrap_or_else(|| SCOPES.to_string()),
    };

    write_token_file(&args.out, &persisted)?;
    println!("✓ Wrote {}", args.out.display());

    if let Some(target) = args.pi_host.as_deref() {
        scp_to_pi(&args.out, target)?;
    } else {
        println!();
        println!("Next step — copy this file to the orchestrator host:");
        println!(
            "  scp {} <user>@<host>:/var/lib/radiobox/spotify/spotify-token.json",
            args.out.display()
        );
        println!("  (Re-run with --pi-host <user@host> to scp inline.)");
    }

    Ok(())
}

fn generate_pkce() -> (String, String) {
    let mut bytes = [0u8; 64];
    rand::thread_rng().fill_bytes(&mut bytes);
    let verifier = URL_SAFE_NO_PAD.encode(bytes);
    let digest = Sha256::digest(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(digest);
    (verifier, challenge)
}

fn random_state() -> String {
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn build_auth_url(client_id: &str, challenge: &str, state: &str) -> String {
    let mut url = String::from("https://accounts.spotify.com/authorize?");
    url.push_str("response_type=code");
    url.push_str("&client_id=");
    url.push_str(&urlencode(client_id));
    url.push_str("&scope=");
    url.push_str(&urlencode(SCOPES));
    url.push_str("&redirect_uri=");
    url.push_str(&urlencode(REDIRECT_URI));
    url.push_str("&code_challenge_method=S256");
    url.push_str("&code_challenge=");
    url.push_str(&urlencode(challenge));
    url.push_str("&state=");
    url.push_str(&urlencode(state));
    url
}

fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => {
                out.push('%');
                out.push_str(&format!("{:02X}", b));
            }
        }
    }
    out
}

fn open_in_browser(url: &str) -> Result<()> {
    let cmd = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(target_os = "linux") {
        "xdg-open"
    } else {
        return Err(anyhow!("auto-open unsupported on this platform"));
    };
    Command::new(cmd)
        .arg(url)
        .spawn()
        .with_context(|| format!("spawning {} {}", cmd, url))?;
    Ok(())
}

fn run_callback_listener() -> Result<(String, String)> {
    let listener = TcpListener::bind("127.0.0.1:8888")
        .context("binding 127.0.0.1:8888 — is another spotify-auth still running?")?;
    listener.set_nonblocking(false).ok();

    loop {
        let (mut stream, _) = listener
            .accept()
            .context("accepting callback connection")?;
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .ok();

        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).context("reading callback request")?;
        if n == 0 {
            continue;
        }
        let req = String::from_utf8_lossy(&buf[..n]).to_string();
        let path = parse_request_path(&req).ok_or_else(|| anyhow!("malformed callback request"))?;

        if !path.starts_with("/callback") {
            // Browser fetching favicon etc. — respond and keep listening.
            let _ = stream.write_all(http_response_404().as_bytes());
            continue;
        }

        let body = http_response_ok("Spotify auth complete — you can close this tab.");
        let _ = stream.write_all(body.as_bytes());
        let _ = stream.flush();

        let params = parse_query(&path);
        if let Some(err) = params.get("error") {
            bail!("Spotify returned error: {}", err);
        }
        let code = params
            .get("code")
            .ok_or_else(|| anyhow!("callback missing ?code"))?
            .to_string();
        let state = params
            .get("state")
            .ok_or_else(|| anyhow!("callback missing ?state"))?
            .to_string();
        return Ok((code, state));
    }
}

fn parse_request_path(req: &str) -> Option<String> {
    let first_line = req.lines().next()?;
    let mut parts = first_line.split_whitespace();
    let _method = parts.next()?;
    let path = parts.next()?;
    Some(path.to_string())
}

fn parse_query(path: &str) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    let Some(q) = path.split_once('?').map(|(_, q)| q) else {
        return map;
    };
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(urldecode(k), urldecode(v));
        }
    }
    map
}

fn urldecode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'+' {
            out.push(b' ');
            i += 1;
        } else if b == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16).unwrap_or(0);
            let lo = (bytes[i + 2] as char).to_digit(16).unwrap_or(0);
            out.push((hi as u8) << 4 | lo as u8);
            i += 3;
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn http_response_ok(body: &str) -> String {
    let body = format!(
        "<!doctype html><html><body style=\"font-family:sans-serif;padding:2rem\"><h2>{}</h2></body></html>",
        body
    );
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

fn http_response_404() -> String {
    let body = "<!doctype html><html><body>not found</body></html>";
    format!(
        "HTTP/1.1 404 Not Found\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

fn exchange_code(client_id: &str, code: &str, verifier: &str) -> Result<TokenResponse> {
    let form = format!(
        "grant_type=authorization_code&code={}&redirect_uri={}&client_id={}&code_verifier={}",
        urlencode(code),
        urlencode(REDIRECT_URI),
        urlencode(client_id),
        urlencode(verifier)
    );

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .context("building reqwest client")?;
    let resp = client
        .post("https://accounts.spotify.com/api/token")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(form)
        .send()
        .context("POST /api/token")?;

    let status = resp.status();
    let text = resp.text().unwrap_or_default();
    if !status.is_success() {
        bail!("token exchange failed: HTTP {} — {}", status, text);
    }
    serde_json::from_str(&text)
        .with_context(|| format!("parsing token response: {}", text))
}

fn write_token_file(path: &PathBuf, tok: &PersistedToken) -> Result<()> {
    let json = serde_json::to_string_pretty(tok).context("serialising token")?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, &json).with_context(|| format!("writing {}", tmp.display()))?;
    let mut perms = fs::metadata(&tmp)?.permissions();
    perms.set_mode(0o600);
    fs::set_permissions(&tmp, perms)?;
    fs::rename(&tmp, path).with_context(|| format!("renaming into {}", path.display()))?;
    Ok(())
}

fn scp_to_pi(local: &PathBuf, target: &str) -> Result<()> {
    let remote = format!("{}:/var/lib/radiobox/spotify/spotify-token.json", target);
    println!("→ scp {} → {}", local.display(), remote);
    let status = Command::new("scp")
        .arg(local)
        .arg(&remote)
        .status()
        .with_context(|| format!("invoking scp to {}", target))?;
    if !status.success() {
        bail!("scp exited non-zero ({})", status);
    }
    println!("✓ scp complete");
    Ok(())
}
