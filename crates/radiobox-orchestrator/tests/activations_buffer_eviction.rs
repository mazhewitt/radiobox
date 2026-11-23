//! activations-buffer: FIFO eviction keeps exactly `cap` stems, drops the
//! oldest-by-timestamp ones, and leaves every survivor's `.wav` + `.json`
//! pair intact. Driven through the public fire-and-forget `record`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use radiobox_orchestrator::activations::{
    ActivationConfig, ActivationEvent, ActivationWriter, IntentInfo, IntentVia, Outcome,
};
use uuid::Uuid;

fn event(idx: u64) -> ActivationEvent {
    ActivationEvent {
        turn_id: Uuid::new_v4(),
        recorded_at: DateTime::<Utc>::from_timestamp_millis(1_700_000_000_000 + idx as i64 * 1000)
            .expect("valid timestamp"),
        wake_confidence: None,
        wav: vec![idx as u8; 8],
        asr: None,
        intent: IntentInfo {
            skill: None,
            via: IntentVia::None,
            command: None,
            args: None,
        },
        outcome: Outcome::Success,
        total_ms: 1,
        error: None,
        route_path: radiobox_orchestrator::skills::RoutePath::Claimed,
        picker_pick: None,
        picker_invalid_response: false,
        picker_kind: None,
        current_provider: radiobox_orchestrator::spotify::Provider::Bbc,
    }
}

/// stem -> set of extensions present (tmp files ignored).
async fn files_by_stem(dir: &Path) -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let Ok(mut rd) = tokio::fs::read_dir(dir).await else {
        return out;
    };
    while let Some(e) = rd.next_entry().await.expect("entry") {
        let name = e.file_name().into_string().unwrap();
        if name.ends_with(".tmp") {
            continue;
        }
        if let Some((stem, ext)) = name.rsplit_once('.') {
            out.entry(stem.to_string()).or_default().insert(ext.to_string());
        }
    }
    out
}

// spec: activations-buffer/eviction-enforces-the-cap
#[tokio::test]
async fn eviction_after_record_105_keeps_newest_100_complete_pairs() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let writer = ActivationWriter::new(ActivationConfig {
        enabled: true,
        dir: tmp.path().to_path_buf(),
        cap: 100,
        max_wav_bytes: 400_000,
    });

    let events: Vec<ActivationEvent> = (0..105).map(event).collect();
    let stem_of = |e: &ActivationEvent| {
        format!(
            "{}_{}",
            e.recorded_at.format("%Y-%m-%dT%H-%M-%S-%3fZ"),
            &e.turn_id.simple().to_string()[..8]
        )
    };
    let expected_all: Vec<String> = events.iter().map(stem_of).collect();

    // Persist one record at a time, waiting (bounded) for each to land.
    for (i, ev) in events.into_iter().enumerate() {
        let want = expected_all[i].clone();
        writer.record(ev);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let files = files_by_stem(tmp.path()).await;
            let landed = files.get(&want).is_some_and(|x| x.len() == 2);
            if landed && files.len() <= 100 {
                break;
            }
            assert!(Instant::now() < deadline, "record {i} did not land");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    let files = files_by_stem(tmp.path()).await;
    assert_eq!(files.len(), 100, "exactly cap stems remain");
    for oldest in &expected_all[..5] {
        assert!(!files.contains_key(oldest), "oldest stem {oldest} must be evicted");
    }
    for kept in &expected_all[5..] {
        let exts = files.get(kept).unwrap_or_else(|| panic!("stem {kept} missing"));
        let want: BTreeSet<String> = ["json".to_string(), "wav".to_string()].into();
        assert_eq!(exts, &want, "stem {kept} must keep both files");
        let wav = std::fs::read(tmp.path().join(format!("{kept}.wav"))).unwrap();
        assert_eq!(wav.len(), 8);
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(tmp.path().join(format!("{kept}.json"))).unwrap())
                .expect("intact json");
        assert_eq!(json["schema"], "radiobox.activation/v1");
    }
}
