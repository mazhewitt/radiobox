//! Multipart ingest for `/listen`: field parsing only. Error *rendering*
//! (span end, spoken error, activation record) stays with the caller.
use axum::extract::Multipart;

pub(super) struct ListenFields {
    pub(super) source: String,
    pub(super) capture_ms: Option<String>,
    pub(super) wake_confidence: Option<String>,
    pub(super) wake_model: Option<String>,
    pub(super) listen_token: Option<u64>,
    pub(super) epoch_field: Option<u64>,
    pub(super) bytes: Option<Vec<u8>>,
}

/// Drain the multipart body into [`ListenFields`]. `Err` carries the
/// multipart error message. An absent/empty `source` normalises to `"cli"`;
/// a missing `file` field is NOT an error here — the caller decides (it
/// needs the parsed `wake_confidence` for the activation record).
pub(super) async fn parse_listen_multipart(
    multipart: &mut Multipart,
) -> Result<ListenFields, String> {
    let mut fields = ListenFields {
        source: "cli".to_string(),
        capture_ms: None,
        wake_confidence: None,
        wake_model: None,
        listen_token: None,
        epoch_field: None,
        bytes: None,
    };
    loop {
        let field = match multipart.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(err) => return Err(err.to_string()),
        };
        let field_name = field.name().map(ToString::to_string);
        let data = match field.bytes().await {
            Ok(data) => data,
            Err(err) => return Err(err.to_string()),
        };
        match field_name.as_deref() {
            Some("file") => fields.bytes = Some(data.to_vec()),
            Some("source") => fields.source = String::from_utf8_lossy(&data).trim().to_string(),
            Some("capture_ms") => {
                fields.capture_ms = Some(String::from_utf8_lossy(&data).trim().to_string())
            }
            Some("wake_confidence") => {
                fields.wake_confidence = Some(String::from_utf8_lossy(&data).trim().to_string())
            }
            Some("wake_model") => {
                fields.wake_model = Some(String::from_utf8_lossy(&data).trim().to_string())
            }
            Some("listen_token") => {
                // Optional — echoed back from the /listening/start
                // response. When present, end_listen uses it to
                // ignore stale-window races. Older satellite builds
                // omit it; end_listen(None) matches the current
                // window for backwards compatibility.
                fields.listen_token = String::from_utf8_lossy(&data).trim().parse().ok();
            }
            Some("epoch") => {
                // Optional — the per-turn epoch echoed up from the
                // satellite (minted at /listening/start). This turn
                // carries it to every dispatch so a superseded turn's
                // canned playback is gated at the satellite and its
                // Piper prose is skipped at the orchestrator. Absent
                // (old satellite) → `0` → unstamped, never gated.
                fields.epoch_field = String::from_utf8_lossy(&data).trim().parse().ok();
            }
            _ => {}
        }
    }

    if fields.source.is_empty() {
        fields.source = "cli".to_string();
    }

    Ok(fields)
}
