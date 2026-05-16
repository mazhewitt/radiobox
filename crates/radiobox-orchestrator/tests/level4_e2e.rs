//! Level-4 regression test: WAV → intent → resolved stream URL → playback.
//!
//! Two modes:
//! - **Default (offline)**: asserts the on-disk snapshots are well-formed and
//!   that each golden WAV is present. No network, no Ollama, no VM. This is
//!   what CI runs.
//! - **`live-pipeline` feature**: drives the real pipeline (real Ollama, real
//!   BBC endpoints) through `voice_bridge::dispatch` with `playback_target =
//!   DryRun`, asserting that what live mode produces still matches the
//!   snapshots — i.e. drift between snapshot and reality is a test failure.
//!
//! Snapshots live under `tests/fixtures/level4/`; regenerate with
//! `RADIOBOX_UPDATE_SNAPSHOTS=1 cargo test -p radiobox-orchestrator --test
//! level4_e2e --features live-pipeline`.

use radiobox_orchestrator::config::{AsrFallback, Config};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[cfg(feature = "live-pipeline")]
const LIVE_DASH_MPD_BASE: &str = "https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/dash/uk/pc_hd_abr_v2/aks";

#[derive(Debug, Clone)]
struct Golden {
    wav: &'static str,
}

fn golden_set() -> Vec<Golden> {
    vec![
        Golden {
            wav: "play-radio-4.wav",
        },
        Golden {
            wav: "play-radio-4-extra.wav",
        },
        Golden {
            wav: "put-on-in-our-time.wav",
        },
        Golden {
            wav: "play-desert-island-discs.wav",
        },
        Golden {
            wav: "set-a-timer-for-10-minutes.wav",
        },
        // Spotify entries (add-spotify-playback tasks 10.4 / 10.5).
        // Routed via the regex-claimed SpotifySkill, NOT the aggregator
        // — so the `live-pipeline` test below skips them. The mocked-
        // tool-call offline test asserts (tool, entity) extraction.
        Golden {
            wav: "play-charli-xcx-on-spotify.wav",
        },
        Golden {
            wav: "hey-jarvis-play-charli-xcx-on-spotify.wav",
        },
        Golden {
            wav: "play-a-ha-on-spotify.wav",
        },
        Golden {
            wav: "play-the-weeknd-on-spotify.wav",
        },
        Golden {
            wav: "play-daily-mix-one-on-spotify.wav",
        },
        Golden {
            wav: "play-release-radar-on-spotify.wav",
        },
        Golden {
            wav: "play-the-playlist-called-daily-mix-2-on-spotify.wav",
        },
        // Re-classified from BBC near-miss to Spotify when the claim
        // regex grew to include `album` — see sounds/manifest.toml.
        Golden {
            wav: "play-six-music-album.wav",
        },
        // Negative case: keyword present, no extractable target.
        Golden {
            wav: "hey-jarvis-play-spotify.wav",
        },
    ]
}

/// True iff this WAV is a Spotify fixture. Used to skip the
/// `live-pipeline` path — Spotify needs a live token + device
/// (separate suite), even though the aggregator now exposes
/// `play_spotify` via the union.
fn is_spotify_golden(wav: &str) -> bool {
    wav.contains("spotify")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Snapshot {
    #[serde(default)]
    expected_tool: Option<String>,
    #[serde(default)]
    expected_entity: Option<String>,
    #[serde(default)]
    expects_stream_url: bool,
    #[serde(default)]
    expect_refusal: bool,
}

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn snapshot_path(wav: &str) -> PathBuf {
    let stem = wav.strip_suffix(".wav").expect("wav suffix");
    manifest_dir().join(format!("tests/fixtures/level4/{stem}.snapshot.toml"))
}

fn sounds_dir() -> PathBuf {
    manifest_dir().join("../../sounds")
}

fn load_snapshot(wav: &str) -> Snapshot {
    let path = snapshot_path(wav);
    let raw = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("missing snapshot for {wav} at {}: {e}", path.display()));
    toml::from_str(&raw).unwrap_or_else(|e| panic!("invalid snapshot for {wav}: {e}"))
}

#[cfg_attr(not(feature = "live-pipeline"), allow(dead_code))]
fn dry_run_config() -> Config {
    Config {
        http_listen: "127.0.0.1:0".to_string(),
        resolver_url: "http://invalid.localhost:0".to_string(),
        socks_proxy: std::env::var("SOCKS_PROXY").ok(),
        vm_ssh: None,
        dry_run: true,
        tts_url: "http://127.0.0.1:8091".to_string(),
        tts_enabled: false,
        tts_timeout_secs: 10,
        whatsapp_bridge_url: "http://127.0.0.1:8092".to_string(),
        shopping_list_group_jid: String::new(),
        timer_state_path: std::path::PathBuf::from("/tmp/radiobox-test-timer.json"),
        satellite_url: "http://127.0.0.1:8081".to_string(),
        chime_file: "timer-fire.wav".to_string(),
        timers_enabled: true,
        asr_enabled: false,
        asr_url: "http://127.0.0.1:8645".to_string(),
        asr_timeout_ms: 500,
        asr_fallback: AsrFallback::GemmaAudio,
        activations_enabled: false,
        activations_dir: std::env::temp_dir()
            .join(format!("radiobox-test-activations-{}", uuid::Uuid::new_v4())),
        activations_cap: 100,
        activations_max_wav_bytes: 400_000,
        wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
        preferences_path: std::env::temp_dir()
            .join(format!("radiobox-test-preferences-{}.json", uuid::Uuid::new_v4())),
        skill_picker_enabled: false,
        skill_picker_kind: radiobox_orchestrator::skills::PickerKind::Llm,
        skill_picker_weights_path: std::path::PathBuf::from("/tmp/radiobox-test-picker-weights.json"),
        skill_picker_confidence_threshold: 0.7,
        spotify_token_path: std::path::PathBuf::from("/tmp/test-spotify-token.json"),
    }
}

#[tokio::test]
async fn level4_e2e_offline_snapshot_assertions() {
    let mut failures = Vec::new();
    for g in golden_set() {
        if let Err(msg) = check_snapshot(&g) {
            failures.push(format!("[{}] {msg}", g.wav));
        }
    }
    assert!(
        failures.is_empty(),
        "level4 snapshot drift:\n - {}",
        failures.join("\n - ")
    );
}

/// Spotify offline regression: build a synthetic `play_spotify` tool
/// call (as if the scoped-dispatch LLM returned it) and assert
/// `extract_structured_query` recovers the snapshot's
/// `expected_entity` via the freeform `query` field. This is the
/// "mocked LLM tool-call, no live Spotify call" path required by
/// add-spotify-playback task 10.4.
///
/// The full end-to-end check (real LLM → real `/mcp/tools/play_spotify`
/// → real Spotify API → librespot playing) lives in task 11.x.
#[test]
fn level4_offline_spotify_mocked_llm_tool_call() {
    use radiobox_orchestrator::skills::spotify::extract_structured_query;
    use radiobox_voice::tools::ToolCall;
    use serde_json::json;

    let mut failures = Vec::new();
    for g in golden_set() {
        if !is_spotify_golden(g.wav) {
            continue;
        }
        let snap = load_snapshot(g.wav);
        if snap.expect_refusal {
            // Negative case: skip the mocked-call check here (its
            // empty-query → 400 path is asserted in
            // `tests/mcp_spotify_contract.rs`).
            continue;
        }
        let want = match snap.expected_entity.as_deref() {
            Some(s) => s.to_string(),
            None => {
                failures.push(format!("[{}] missing expected_entity", g.wav));
                continue;
            }
        };

        let tool_call = ToolCall {
            name: "play_spotify".to_string(),
            arguments: json!({
                "query": want.clone(),
                "heard_text": format!("(mocked) {}", g.wav),
            }),
        };
        let q = extract_structured_query(&tool_call);
        let got = q.query.clone().unwrap_or_default();
        if got != want {
            failures.push(format!(
                "[{}] extract_structured_query mismatch: expected {want:?}, got {got:?}",
                g.wav
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "spotify mocked tool-call drift:\n - {}",
        failures.join("\n - ")
    );
}

fn check_snapshot(g: &Golden) -> Result<(), String> {
    let snap = load_snapshot(g.wav);

    // Refusal entries assert the no-tool-call path; everything else asserts
    // (tool, entity) is named.
    if snap.expect_refusal {
        if snap.expected_tool.is_some() || snap.expected_entity.is_some() {
            return Err("refusal snapshot must not name a tool or entity".into());
        }
    } else {
        let tool = snap
            .expected_tool
            .as_deref()
            .ok_or("non-refusal snapshot must set expected_tool")?;
        if tool.is_empty() {
            return Err("expected_tool is empty".into());
        }
        let entity = snap
            .expected_entity
            .as_deref()
            .ok_or("non-refusal snapshot must set expected_entity")?;
        if entity.is_empty() {
            return Err("expected_entity is empty".into());
        }
    }

    let wav_path = sounds_dir().join(g.wav);
    if !wav_path.exists() {
        return Err(format!("golden WAV missing at {}", wav_path.display()));
    }

    Ok(())
}

#[cfg(feature = "live-pipeline")]
mod live {
    use super::*;
    use radiobox_common::types::ContentType;
    use radiobox_orchestrator::resolve;
    use radiobox_orchestrator::voice_bridge;
    use radiobox_voice::{Input, ResolvedPlayable, VoiceConfig};

    #[tokio::test]
    async fn level4_e2e_live_pipeline() {
        let cfg = dry_run_config();
        let voice_cfg = VoiceConfig::default();
        let update = std::env::var("RADIOBOX_UPDATE_SNAPSHOTS").ok().is_some();

        let mut failures = Vec::new();
        for g in golden_set() {
            if let Err(msg) = run_live_one(&g, &cfg, &voice_cfg, update).await {
                failures.push(format!("[{}] {msg}", g.wav));
            }
        }
        assert!(
            failures.is_empty(),
            "level4 live failures:\n - {}",
            failures.join("\n - ")
        );
    }

    async fn run_live_one(
        g: &Golden,
        cfg: &Config,
        voice_cfg: &VoiceConfig,
        update: bool,
    ) -> Result<(), String> {
        // Spotify's primary path is the regex-claimed SpotifySkill +
        // a scoped LLM call (tools=[play_spotify]). The aggregator's
        // tool union now ALSO includes `play_spotify` as an
        // ASR-degraded safety net, but live E2E Spotify still requires
        // a real Spotify token and a live librespot device — neither
        // of which are part of this fixture harness — so skip Spotify
        // goldens here. End-to-end Spotify lives in the
        // add-spotify-playback task 11.x suite.
        if super::is_spotify_golden(g.wav) {
            return Ok(());
        }

        let bytes =
            std::fs::read(sounds_dir().join(g.wav)).map_err(|e| format!("read WAV: {e}"))?;

        let intent_result = radiobox_voice::intent(Input::audio(bytes), voice_cfg).await;

        let snap = load_snapshot(g.wav);

        match intent_result {
            Err(e) => {
                if !snap.expect_refusal {
                    return Err(format!("intent errored unexpectedly: {e}"));
                }
                Ok(())
            }
            Ok(resolved) => {
                let (tool, entity) = describe(&resolved.playable);
                if update {
                    write_snapshot(g.wav, &tool, entity.as_deref())
                        .map_err(|e| format!("write snapshot: {e}"))?;
                    return Ok(());
                }

                if snap.expect_refusal {
                    return Err(format!(
                        "expected refusal but model produced tool={tool} entity={entity:?}"
                    ));
                }
                let want_tool = snap.expected_tool.as_deref().unwrap_or("");
                if tool != want_tool {
                    return Err(format!("tool drift: expected {want_tool:?}, got {tool:?}"));
                }
                if let Some(want_entity) = snap.expected_entity.as_deref() {
                    let got = entity.clone().unwrap_or_default();
                    if !got.eq_ignore_ascii_case(want_entity) {
                        return Err(format!(
                            "entity drift: expected {want_entity:?}, got {got:?}"
                        ));
                    }
                }

                // Run the dispatch (resolve + dry_run playback) so URL reachability
                // is asserted live for cases that resolve to a stream.
                if snap.expects_stream_url {
                    voice_bridge::dispatch(cfg, &resolved)
                        .await
                        .map_err(|e| format!("dispatch failed: {e}"))?;
                }
                Ok(())
            }
        }
    }

    #[tokio::test]
    async fn level4_live_radio4_resolves_to_dash_mpd() {
        let cfg = dry_run_config();
        let Some(_) = cfg.socks_proxy.as_deref() else {
            eprintln!("SKIPPED (set SOCKS_PROXY to enable live Radio 4 MPD probe)");
            return;
        };

        let voice_cfg = VoiceConfig::default();
        let bytes = std::fs::read(sounds_dir().join("play-radio-4.wav"))
            .expect("failed to read play-radio-4.wav");
        let intent = radiobox_voice::intent(Input::audio(bytes), &voice_cfg)
            .await
            .expect("live intent failed");

        let station_id = match &intent.playable {
            ResolvedPlayable::LiveStation(id) => id.clone(),
            other => panic!("expected live station intent, got {other:?}"),
        };
        assert_eq!(station_id, "bbc_radio_fourfm");

        let resolved = resolve::resolve(&cfg, ContentType::LiveRadio, &station_id)
            .await
            .expect("live radio resolution failed");

        assert_eq!(
            resolved.stream_url,
            format!("{LIVE_DASH_MPD_BASE}/{station_id}.mpd")
        );

        let status = cfg
            .proxied_client()
            .expect("SOCKS proxy should be configured for live Radio 4 probe")
            .head(&resolved.stream_url)
            .send()
            .await
            .expect("proxied HEAD failed")
            .status()
            .as_u16();

        assert!(
            matches!(status, 200 | 206 | 301 | 302),
            "unexpected proxied HEAD status: {status}"
        );
    }

    fn describe(p: &ResolvedPlayable) -> (String, Option<String>) {
        match p {
            ResolvedPlayable::LiveStation(id) => ("play_live_radio".into(), Some(id.clone())),
            ResolvedPlayable::Audio(name) => ("play_audio".into(), Some(name.clone())),
            ResolvedPlayable::Search(q) => ("search".into(), Some(q.clone())),
            ResolvedPlayable::Playback(_) => ("playback_control".into(), None),
            ResolvedPlayable::NowPlaying => ("now_playing".into(), None),
        }
    }

    fn write_snapshot(wav: &str, tool: &str, entity: Option<&str>) -> std::io::Result<()> {
        let path = snapshot_path(wav);
        let body = format!(
            "# Regenerated by `RADIOBOX_UPDATE_SNAPSHOTS=1 cargo test ... --features live-pipeline`\n\
             expected_tool = \"{tool}\"\n\
             expected_entity = \"{}\"\n\
             expects_stream_url = true\n\
             expect_refusal = false\n",
            entity.unwrap_or("")
        );
        std::fs::write(path, body)
    }
}
