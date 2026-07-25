//! Level-4 regression test: snapshot integrity for the WAV → intent fixtures.
//!
//! Asserts the on-disk snapshots are well-formed and that each golden WAV is
//! present. The live-pipeline driver that fed WAVs directly to the LLM was
//! removed when the voice intent path went text-only — `radiobox_voice::intent`
//! no longer accepts audio. End-to-end coverage now lives in `make test-vm`
//! (ASR + orchestrator + resolver).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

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
    /// Expected `episode` selector token (add-spotify-episode-selector).
    /// Absent on non-selector rows; `#[serde(default)]` keeps older
    /// fixtures parsing.
    #[serde(default)]
    expected_episode: Option<String>,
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
    use radiobox_orchestrator::skills::spotify::intent::extract_structured_query;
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
            ..Default::default()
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

/// add-spotify-episode-selector task 6: the episode-selector snapshot
/// rows carry the expected `show` + `episode` pairing, and a tool call
/// built from those fields round-trips through `extract_structured_query`
/// (pins the post-LLM read). The negative row asserts `episode` stays
/// unset for a bare podcast request (over-extraction guard).
#[test]
fn episode_selector_snapshots_carry_show_and_episode() {
    use radiobox_orchestrator::skills::spotify::intent::extract_structured_query;
    use radiobox_voice::tools::ToolCall;
    use serde_json::json;

    fn load(stem: &str) -> Snapshot {
        let path = manifest_dir().join(format!("tests/fixtures/level4/{stem}.snapshot.toml"));
        let raw = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("missing selector snapshot {stem}: {e}"));
        toml::from_str(&raw).unwrap_or_else(|e| panic!("invalid selector snapshot {stem}: {e}"))
    }

    // (fixture stem, expected show, expected episode token)
    let positives = [
        ("play-the-previous-hard-fork", "Hard Fork", "previous"),
        ("play-episode-5-of-hard-fork", "Hard Fork", "5"),
        ("play-yesterdays-pivot", "Pivot", "yesterday"),
        ("play-mondays-pivot", "Pivot", "Monday"),
    ];
    for (stem, show, episode) in positives {
        let snap = load(stem);
        assert_eq!(
            snap.expected_tool.as_deref(),
            Some("play_spotify"),
            "{stem}"
        );
        assert_eq!(snap.expected_entity.as_deref(), Some(show), "{stem} show");
        assert_eq!(
            snap.expected_episode.as_deref(),
            Some(episode),
            "{stem} episode"
        );
        // Round-trip the post-LLM read: a tool call carrying the fixture's
        // show + episode must yield exactly those structured fields.
        let q = extract_structured_query(&ToolCall {
            name: "play_spotify".to_string(),
            arguments: json!({
                "show": show,
                "episode": episode,
                "heard_text": format!("(mocked) {stem}"),
            }),
            ..Default::default()
        });
        assert_eq!(q.show.as_deref(), Some(show), "{stem} extracted show");
        assert_eq!(
            q.episode.as_deref(),
            Some(episode),
            "{stem} extracted episode"
        );
    }

    // Negative row: bare podcast request → episode unset.
    let neg = load("play-the-podcast-hard-fork-no-episode");
    assert_eq!(neg.expected_entity.as_deref(), Some("Hard Fork"));
    assert!(
        neg.expected_episode.is_none(),
        "negative row must not set expected_episode"
    );
    let q = extract_structured_query(&ToolCall {
        name: "play_spotify".to_string(),
        arguments: json!({ "show": "Hard Fork", "heard_text": "(mocked) bare podcast" }),
        ..Default::default()
    });
    assert_eq!(q.show.as_deref(), Some("Hard Fork"));
    assert!(q.episode.is_none(), "bare podcast must leave episode unset");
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
