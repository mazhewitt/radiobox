//! Rolling on-disk capture of wake-triggered utterances.
//!
//! See `openspec/changes/activations-buffer/specs/activations-buffer/spec.md`.
//! Records are written fire-and-forget by `/listen` after the response is
//! built. The schema is `radiobox.activation/v1`; see `serialize_event` for
//! the on-disk JSON shape. FIFO eviction keeps the directory bounded by
//! `cap` stems, sorted by the timestamp embedded in the filename.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{json, Map, Value};
use tokio::sync::Mutex;
use uuid::Uuid;

const SCHEMA: &str = "radiobox.activation/v1";

#[derive(Debug, Clone)]
pub struct ActivationConfig {
    pub enabled: bool,
    pub dir: PathBuf,
    pub cap: usize,
    pub max_wav_bytes: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct AsrInfo {
    pub engine: String,
    pub transcript: String,
    pub dur_ms_server: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct IntentInfo {
    /// Kebab-case skill id; `None` (serialised `null`) when no skill ran,
    /// e.g. a multipart validation failure before routing.
    pub skill: Option<String>,
    pub via: IntentVia,
    pub command: Option<String>,
    pub args: Option<Value>,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum IntentVia {
    Regex,
    Llm,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Success,
    Error,
    Refused,
}

#[derive(Debug, Clone)]
pub struct ActivationEvent {
    pub turn_id: Uuid,
    pub recorded_at: DateTime<Utc>,
    /// OpenWakeWord confidence reported by the satellite at capture time.
    /// `None` when the satellite omitted it (e.g. CLI-injected audio or an
    /// older build). Persisted so the retry-cluster / false-positive analysis
    /// can join confidence against outcome without consulting journald.
    pub wake_confidence: Option<f32>,
    pub wav: Vec<u8>,
    pub asr: Option<AsrInfo>,
    pub intent: IntentInfo,
    pub outcome: Outcome,
    pub total_ms: u64,
    pub error: Option<String>,
    /// Which router path produced the outcome — per the `skill-routing`
    /// capability's `route_path` diagnostic. See
    /// `openspec/changes/skill-claim-router-weather-spike/specs/skill-routing/spec.md`.
    pub route_path: crate::skills::RoutePath,
    /// Only set when `route_path == PickerRouted` — the skill id the
    /// picker chose.
    pub picker_pick: Option<String>,
    /// True when the picker emitted a token outside the offered id set
    /// and the router fell through to the aggregator.
    pub picker_invalid_response: bool,
    /// Which picker mechanism produced the pick — `classifier`,
    /// `classifier_fallback_llm`, or `llm`. `None` for claim and
    /// aggregator-fallthrough paths.
    pub picker_kind: Option<crate::skills::PickerMechanism>,
    /// Content provider that owned playback at the time the activation
    /// finished — `bbc` or `spotify`. Surfaced alongside `route_path` so
    /// reviewers can see which backend a turn flowed through (e.g. for
    /// distinguishing Spotify-pause from BBC-pause on `playback_control`
    /// turns).
    pub current_provider: crate::spotify::Provider,
}

#[derive(Clone)]
pub struct ActivationWriter {
    inner: Arc<WriterInner>,
}

struct WriterInner {
    config: ActivationConfig,
    lock: Mutex<()>,
}

impl ActivationWriter {
    pub fn new(config: ActivationConfig) -> Self {
        Self {
            inner: Arc::new(WriterInner {
                config,
                lock: Mutex::new(()),
            }),
        }
    }

    pub fn enabled(&self) -> bool {
        self.inner.config.enabled
    }

    /// Fire-and-forget. Spawns a tokio task; never blocks the caller.
    pub fn record(&self, event: ActivationEvent) {
        if !self.inner.config.enabled {
            return;
        }
        if event.wav.len() > self.inner.config.max_wav_bytes {
            tracing::info!(
                turn_id = %event.turn_id,
                wav_bytes = event.wav.len(),
                max_wav_bytes = self.inner.config.max_wav_bytes,
                "[activations] dropping oversized WAV"
            );
            return;
        }
        let inner = self.inner.clone();
        tokio::spawn(async move {
            if let Err(err) = write_one(&inner, &event).await {
                tracing::warn!(
                    turn_id = %event.turn_id,
                    error = %err,
                    "[activations] write failed"
                );
            }
        });
    }

    /// Synchronous variant for tests — does not spawn.
    #[cfg(test)]
    async fn record_sync(&self, event: ActivationEvent) -> std::io::Result<()> {
        if !self.inner.config.enabled {
            return Ok(());
        }
        if event.wav.len() > self.inner.config.max_wav_bytes {
            return Ok(());
        }
        write_one(&self.inner, &event).await
    }
}

async fn write_one(inner: &WriterInner, event: &ActivationEvent) -> std::io::Result<()> {
    tokio::fs::create_dir_all(&inner.config.dir).await?;

    let stem = filename_stem(&event.recorded_at, &event.turn_id);
    let dir = &inner.config.dir;
    let wav_path = dir.join(format!("{stem}.wav"));
    let json_path = dir.join(format!("{stem}.json"));
    let wav_tmp = dir.join(format!("{stem}.wav.tmp"));
    let json_tmp = dir.join(format!("{stem}.json.tmp"));

    let json_bytes = serialize_event(event);

    tokio::fs::write(&wav_tmp, &event.wav).await?;
    tokio::fs::write(&json_tmp, &json_bytes).await?;
    tokio::fs::rename(&wav_tmp, &wav_path).await?;
    tokio::fs::rename(&json_tmp, &json_path).await?;

    let _guard = inner.lock.lock().await;
    if let Err(err) = evict(&inner.config.dir, inner.config.cap).await {
        tracing::warn!(error = %err, "[activations] eviction failed");
    }

    Ok(())
}

fn provider_label(provider: crate::spotify::Provider) -> &'static str {
    match provider {
        crate::spotify::Provider::Bbc => "bbc",
        crate::spotify::Provider::Spotify => "spotify",
    }
}

fn filename_stem(recorded_at: &DateTime<Utc>, turn_id: &Uuid) -> String {
    let ts = recorded_at.format("%Y-%m-%dT%H-%M-%S-%3fZ");
    let hex = turn_id.simple().to_string();
    format!("{ts}_{}", &hex[..8])
}

fn serialize_event(event: &ActivationEvent) -> Vec<u8> {
    let mut obj = Map::new();
    obj.insert("schema".into(), Value::String(SCHEMA.into()));
    obj.insert("turn_id".into(), Value::String(event.turn_id.to_string()));
    obj.insert(
        "recorded_at".into(),
        Value::String(
            event
                .recorded_at
                .format("%Y-%m-%dT%H:%M:%S%.3fZ")
                .to_string(),
        ),
    );
    obj.insert(
        "wake_confidence".into(),
        match event.wake_confidence {
            Some(c) => json!(c),
            None => Value::Null,
        },
    );
    obj.insert(
        "asr".into(),
        match &event.asr {
            None => Value::Null,
            Some(a) => json!({
                "engine": a.engine,
                "transcript": a.transcript,
                "dur_ms_server": a.dur_ms_server,
            }),
        },
    );
    obj.insert(
        "intent".into(),
        json!({
            "skill": event.intent.skill,
            "via": event.intent.via,
            "command": event.intent.command,
            "args": event.intent.args,
        }),
    );
    obj.insert(
        "routing".into(),
        json!({
            "route_path": event.route_path.as_str(),
            "picker_pick": event.picker_pick,
            "picker_invalid_response": event.picker_invalid_response,
            "picker_kind": event.picker_kind.map(|k| k.as_str()),
            "current_provider": provider_label(event.current_provider),
        }),
    );
    obj.insert(
        "outcome".into(),
        serde_json::to_value(event.outcome).unwrap(),
    );
    obj.insert(
        "total_ms".into(),
        Value::Number(serde_json::Number::from(event.total_ms)),
    );
    if let Some(err) = &event.error {
        obj.insert("error".into(), Value::String(err.clone()));
    }
    serde_json::to_vec_pretty(&Value::Object(obj)).expect("serialize activation event")
}

async fn evict(dir: &Path, cap: usize) -> std::io::Result<()> {
    let mut stems: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    let mut rd = tokio::fs::read_dir(dir).await?;
    while let Some(entry) = rd.next_entry().await? {
        let path = entry.path();
        let name = match path.file_name().and_then(|n| n.to_str()) {
            Some(n) => n,
            None => continue,
        };
        // Skip in-flight tmp files (live in the same dir during write).
        if name.ends_with(".tmp") {
            continue;
        }
        let stem = match name.rsplit_once('.') {
            Some((s, "wav")) | Some((s, "json")) => s.to_string(),
            _ => continue,
        };
        stems.entry(stem).or_default().push(path);
    }

    if stems.len() <= cap {
        return Ok(());
    }

    let drop_count = stems.len() - cap;
    let to_drop: Vec<Vec<PathBuf>> = stems.values().take(drop_count).cloned().collect();
    for files in to_drop {
        for file in files {
            if let Err(err) = tokio::fs::remove_file(&file).await {
                tracing::warn!(path = ?file, error = %err, "[activations] remove failed");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tempfile::TempDir;

    fn make_event(idx: u64, wav_len: usize) -> ActivationEvent {
        let recorded_at = DateTime::<Utc>::from_timestamp_millis(1_700_000_000_000 + idx as i64)
            .expect("valid timestamp");
        ActivationEvent {
            turn_id: Uuid::new_v4(),
            recorded_at,
            wake_confidence: Some(0.75),
            wav: vec![0u8; wav_len],
            asr: Some(AsrInfo {
                engine: "test".into(),
                transcript: "hello".into(),
                dur_ms_server: 42,
            }),
            intent: IntentInfo {
                skill: Some("monolithic".into()),
                via: IntentVia::Regex,
                command: Some("play_live_radio".into()),
                args: Some(json!({ "station": "bbc_radio_fourfm" })),
            },
            outcome: Outcome::Success,
            total_ms: 1234,
            error: None,
            route_path: crate::skills::RoutePath::Claimed,
            picker_pick: None,
            picker_invalid_response: false,
            picker_kind: None,
            current_provider: crate::spotify::Provider::Bbc,
        }
    }

    fn cfg(dir: PathBuf, enabled: bool, cap: usize, max_wav_bytes: usize) -> ActivationConfig {
        ActivationConfig {
            enabled,
            dir,
            cap,
            max_wav_bytes,
        }
    }

    async fn list_stems(dir: &Path) -> Vec<String> {
        let mut stems = std::collections::BTreeSet::new();
        let mut rd = tokio::fs::read_dir(dir).await.unwrap();
        while let Some(e) = rd.next_entry().await.unwrap() {
            let name = e.file_name().into_string().unwrap();
            if name.ends_with(".tmp") {
                continue;
            }
            if let Some((stem, _)) = name.rsplit_once('.') {
                stems.insert(stem.to_string());
            }
        }
        stems.into_iter().collect()
    }

    #[tokio::test]
    async fn record_writes_pair() {
        let tmp = TempDir::new().unwrap();
        let writer = ActivationWriter::new(cfg(tmp.path().to_path_buf(), true, 100, 400_000));
        writer.record_sync(make_event(0, 16)).await.unwrap();
        let stems = list_stems(tmp.path()).await;
        assert_eq!(stems.len(), 1);
        let stem = &stems[0];
        assert!(tmp.path().join(format!("{stem}.wav")).exists());
        assert!(tmp.path().join(format!("{stem}.json")).exists());
    }

    #[tokio::test]
    async fn evict_caps_at_n() {
        let tmp = TempDir::new().unwrap();
        let cap = 5;
        let writer = ActivationWriter::new(cfg(tmp.path().to_path_buf(), true, cap, 400_000));
        for i in 0..(cap + 5) as u64 {
            writer.record_sync(make_event(i, 8)).await.unwrap();
        }
        let stems = list_stems(tmp.path()).await;
        assert_eq!(stems.len(), cap, "expected exactly cap stems");
        // Stems are timestamp-prefixed and sortable; the surviving 5 should be
        // the highest indices (5..=9).
        let smallest = stems.first().unwrap();
        let largest = stems.last().unwrap();
        assert!(largest > smallest);
    }

    #[tokio::test]
    async fn oversized_wav_dropped() {
        let tmp = TempDir::new().unwrap();
        let writer = ActivationWriter::new(cfg(tmp.path().to_path_buf(), true, 100, 16));
        writer.record_sync(make_event(0, 32)).await.unwrap();
        let stems = list_stems(tmp.path()).await;
        assert!(stems.is_empty(), "oversized WAV must be dropped");
    }

    #[tokio::test]
    async fn disabled_is_noop() {
        let tmp = TempDir::new().unwrap();
        let writer = ActivationWriter::new(cfg(tmp.path().to_path_buf(), false, 100, 400_000));
        for i in 0..10 {
            writer.record_sync(make_event(i, 16)).await.unwrap();
        }
        // Directory may not even exist yet — that's fine; treat as empty.
        let exists = tmp.path().exists();
        if exists {
            let stems = list_stems(tmp.path()).await;
            assert!(stems.is_empty());
        }
    }

    #[tokio::test]
    async fn fire_and_forget_record_writes() {
        let tmp = TempDir::new().unwrap();
        let writer = ActivationWriter::new(cfg(tmp.path().to_path_buf(), true, 100, 400_000));
        writer.record(make_event(0, 16));
        // Give the spawned task a beat to land the file.
        for _ in 0..50 {
            if list_stems(tmp.path()).await.len() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(list_stems(tmp.path()).await.len(), 1);
    }

    #[test]
    fn schema_is_radiobox_activation_v1() {
        let event = make_event(0, 0);
        let bytes = serialize_event(&event);
        let parsed: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed["schema"], json!("radiobox.activation/v1"));
        assert_eq!(parsed["intent"]["skill"], json!("monolithic"));
        assert_eq!(parsed["intent"]["via"], json!("regex"));
        assert_eq!(parsed["outcome"], json!("success"));
    }

    #[test]
    fn routing_carries_current_provider() {
        let mut event = make_event(0, 0);
        event.current_provider = crate::spotify::Provider::Spotify;
        let parsed: Value = serde_json::from_slice(&serialize_event(&event)).unwrap();
        assert_eq!(parsed["routing"]["current_provider"], json!("spotify"));

        event.current_provider = crate::spotify::Provider::Bbc;
        let parsed: Value = serde_json::from_slice(&serialize_event(&event)).unwrap();
        assert_eq!(parsed["routing"]["current_provider"], json!("bbc"));
    }

    #[test]
    fn wake_confidence_serialised_when_present_and_null_when_absent() {
        let event = make_event(0, 0);
        let parsed: Value = serde_json::from_slice(&serialize_event(&event)).unwrap();
        assert_eq!(parsed["wake_confidence"], json!(0.75));

        let mut event2 = make_event(0, 0);
        event2.wake_confidence = None;
        let parsed2: Value = serde_json::from_slice(&serialize_event(&event2)).unwrap();
        assert!(parsed2["wake_confidence"].is_null());
    }

    #[test]
    fn null_asr_serialised_as_null() {
        let mut event = make_event(0, 0);
        event.asr = None;
        let bytes = serialize_event(&event);
        let parsed: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(parsed["asr"].is_null());
    }

    #[test]
    fn error_field_present_only_when_set() {
        let mut event = make_event(0, 0);
        event.outcome = Outcome::Error;
        event.error = Some("boom".into());
        let bytes = serialize_event(&event);
        let parsed: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed["error"], json!("boom"));

        let event2 = make_event(0, 0);
        let bytes2 = serialize_event(&event2);
        let parsed2: Value = serde_json::from_slice(&bytes2).unwrap();
        assert!(parsed2.get("error").is_none());
    }

    #[test]
    fn filename_stem_format_is_sortable() {
        let ts = DateTime::<Utc>::from_timestamp_millis(1_700_000_000_123).unwrap();
        let id = Uuid::parse_str("11223344-5566-7788-99aa-bbccddeeff00").unwrap();
        let stem = filename_stem(&ts, &id);
        assert!(stem.starts_with("2023-"));
        assert!(stem.ends_with("_11223344"));
    }
}
