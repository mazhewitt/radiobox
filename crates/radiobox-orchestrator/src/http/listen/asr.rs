//! ASR step for `/listen`. The router (in `post_listen`) walks the skills
//! on the transcript text — the regex/LLM split lives inside each skill's
//! `try_dispatch`. ASR's job here is just to get a transcript (or decide
//! the fallback shape when transcription fails).
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::response::{IntoResponse, Response};
use radiobox_asr_client::{AsrClient, AsrClientError, TranscribeResponse};
use radiobox_common::span::SpanGuard;
use uuid::Uuid;

use crate::config::AsrFallback;
use crate::server::ServerState;

use super::super::errors::AppError;

/// Outcome of [`transcribe_with_retry`]: the final RPC result, plus (when a
/// retry fired) the wall-clock duration of the failed first attempt.
struct RetryOutcome {
    result: Result<TranscribeResponse, AsrClientError>,
    /// `Some(first_attempt_ms)` when a retry was issued, `None` when the
    /// first attempt was the only attempt.
    retried_after_ms: Option<u64>,
}

/// Did this error mean "the fast-path deadline expired", regardless of which
/// side of the RPC noticed first?
///
/// One physical deadline miss can wear either of two faces.
/// `AsrClient::transcribe` bounds the call with a local
/// `tokio::time::timeout` AND sends a `grpc-timeout` header carrying the
/// SAME duration, so the client's timer and the server's own enforcement
/// race:
///
/// - client wins → `Timeout`, produced by `transcribe`'s own
///   `tokio::time::timeout` arm. Note this path never receives a status at
///   all, so it does NOT go through `map_status`.
/// - server wins → `ServerError { code: Cancelled, message: "Timeout expired" }`.
///   That is tonic's server-side `grpc-timeout` enforcement, which always
///   answers `Status::cancelled("Timeout expired")` — never
///   `DeadlineExceeded`.
///
/// The real 2026-07-21 incident wore the SECOND face — its recorded error was
/// "ASR server returned Cancelled: Timeout expired". Treating only `Timeout`
/// as a deadline miss would therefore fail to retry the exact turns this
/// change exists to rescue.
///
/// Test-coverage caveat: the stub in this module's tests provokes the
/// `Timeout` half by returning an explicit `DeadlineExceeded` status
/// (`map_status` maps that to `Timeout`), which is a real code path but NOT
/// the one prod takes — `radiobox-asr-server` sets no `Server::builder()
/// .timeout(..)` and never returns that code, so in prod `Timeout` arises
/// only from the client-local timer. Simulating that faithfully means
/// sleeping past the deadline, which makes the client/server race genuinely
/// non-deterministic under test load. The `Cancelled` half is exercised
/// exactly as prod produces it.
///
/// `Cancelled` is safe to read as a deadline TODAY because the only
/// cancellation source on this path is that header — verified: the ASR
/// server sets no server-side timeout and returns no explicit `Cancelled`.
/// That is an invariant about a different crate and nothing pins it down: if
/// `radiobox-asr-server` ever adds `Server::builder().timeout(..)`, requests
/// blowing THAT budget would also arrive here as `Cancelled` and be retried.
fn is_deadline_miss(err: &AsrClientError) -> bool {
    matches!(
        err,
        AsrClientError::Timeout { .. }
            | AsrClientError::ServerError {
                code: radiobox_asr_client::Code::Cancelled,
                ..
            }
    )
}

/// Pause before retrying a transient `Unavailable`. A failed TCP connect
/// returns in single-digit ms, so without a pause the retry would usually
/// race the same Wi-Fi drop that caused it. Kept well under the fast-path
/// budget so a genuinely dead ASR adds ~this much latency, not a second budget.
const UNAVAILABLE_RETRY_BACKOFF: Duration = Duration::from_millis(250);

/// Issue one `transcribe` RPC; retry exactly once on a transient failure:
///
/// - a deadline miss ([`is_deadline_miss`]) — retried with the same
///   `timeout_ms` budget;
/// - `Unavailable` ([`is_transient_unavailable`]) — a failed connect or a
///   dropped transport, retried after [`UNAVAILABLE_RETRY_BACKOFF`].
///
/// Any other error, or a success, returns immediately unretried. Never more
/// than two attempts.
///
/// The deadline case rescues the shared-host GPU contention case (Mac Studio
/// re-warming gemma stalls whisper pre-compute long enough to blow the
/// fast-path deadline, but the transcript is ready fractionally later — see
/// .scratch/archive/asr-deadline-miss-during-ollama-rewarm/README.md). The
/// `Unavailable` case rescues the 2026-11-23 Pi outage, where the Wi-Fi link
/// to the Mac Studio dropped for seconds at a time while the server was up.
///
/// Deliberately does NOT retry a non-`Cancelled` `ServerError` or
/// `InvalidResponse`: those are not transient connectivity failures.
async fn transcribe_with_retry(
    asr: &AsrClient,
    wav: &[u8],
    turn_id: &str,
    timeout_ms: u64,
) -> RetryOutcome {
    let first_start = Instant::now();
    let first = asr.transcribe(wav, turn_id, timeout_ms).await;

    match first {
        Err(ref err) if is_deadline_miss(err) => {
            let first_attempt_ms = first_start.elapsed().as_millis() as u64;
            tracing::warn!(
                event = "asr.fast_path_retry",
                turn_id,
                first_attempt_ms,
                timeout_ms,
                "[listen] ASR fast-path deadline miss; retrying once"
            );
            let second = asr.transcribe(wav, turn_id, timeout_ms).await;
            RetryOutcome {
                result: second,
                retried_after_ms: Some(first_attempt_ms),
            }
        }
        Err(ref err) if is_transient_unavailable(err) => {
            let first_attempt_ms = first_start.elapsed().as_millis() as u64;
            tracing::warn!(
                event = "asr.unavailable_retry",
                turn_id,
                first_attempt_ms,
                backoff_ms = UNAVAILABLE_RETRY_BACKOFF.as_millis() as u64,
                "[listen] ASR unavailable; retrying once after backoff"
            );
            tokio::time::sleep(UNAVAILABLE_RETRY_BACKOFF).await;
            let second = asr.transcribe(wav, turn_id, timeout_ms).await;
            RetryOutcome {
                result: second,
                retried_after_ms: Some(first_attempt_ms),
            }
        }
        other => RetryOutcome {
            result: other,
            retried_after_ms: None,
        },
    }
}

/// `Unavailable` is tonic's code for a failed connect or a dropped transport.
/// Retried once by [`transcribe_with_retry`].
fn is_transient_unavailable(err: &AsrClientError) -> bool {
    matches!(err, AsrClientError::Unavailable { .. })
}

/// Outcome of the ASR step.
pub(super) enum AsrOutcome {
    /// ASR succeeded — the transcript drives routing.
    Transcribed(crate::activations::AsrInfo),
    /// ASR failed under `RADIOBOX_ASR_FALLBACK=gemma_text` — route with a
    /// placeholder text.
    FallThroughText(String),
    /// ASR failed under `RADIOBOX_ASR_FALLBACK=error` — return this 5xx.
    ServeError(Response),
}

/// Run ASR + regex pre-parser. Emits `voice.asr` and `voice.regex_match` spans
/// per the latency-observability delta.
pub(super) async fn try_asr_fast_path(
    state: &Arc<ServerState>,
    wav: &[u8],
    turn_id: Uuid,
) -> AsrOutcome {
    let cfg = &state.config;
    let mut asr_span = SpanGuard::start("orchestrator", "voice.asr", turn_id);
    asr_span.set_attr("url", cfg.asr_url.clone());
    asr_span.set_attr("timeout_ms", cfg.asr_timeout_ms as i64);

    let outcome =
        transcribe_with_retry(&state.asr, wav, &turn_id.to_string(), cfg.asr_timeout_ms).await;
    if let Some(first_attempt_ms) = outcome.retried_after_ms {
        asr_span.set_attr("retried", true);
        asr_span.set_attr("retry_first_attempt_ms", first_attempt_ms as i64);
    }
    let resp = outcome.result;

    let asr_info = match resp {
        Ok(r) => {
            asr_span.set_attr("transcript_len", r.transcript.chars().count() as i64);
            asr_span.set_attr("dur_ms_server", r.dur_ms as i64);
            asr_span.set_attr("model_id", r.model_id.clone());
            asr_span.end(true);
            crate::activations::AsrInfo {
                engine: r.model_id,
                transcript: r.transcript.trim().to_lowercase(),
                dur_ms_server: r.dur_ms as u32,
            }
        }
        Err(err) => {
            tracing::warn!(error = %err, "[listen] ASR fast-path failed");
            asr_span.set_attr("error_kind", error_kind(&err));
            asr_span.set_attr("error", err.to_string());
            asr_span.end(false);
            return outcome_for_asr_error(cfg.asr_fallback, &err);
        }
    };
    AsrOutcome::Transcribed(asr_info)
}

/// Bounded, low-cardinality label for the `voice.asr` span's `error_kind`
/// attribute — the aggregatable form the latency-observability capability
/// specifies. The sibling `error` attribute keeps the full Display string for
/// a human reading one turn; this is what you group by.
fn error_kind(err: &AsrClientError) -> &'static str {
    match err {
        AsrClientError::Timeout { .. } => "timeout",
        AsrClientError::Unavailable { .. } => "unavailable",
        // A deadline miss the SERVER noticed first arrives as a Cancelled
        // status (see `is_deadline_miss`); label it as the timeout it is
        // rather than burying it in `server_error`, or the "how often do we
        // miss the deadline?" query undercounts by exactly the population
        // that motivated the retry.
        AsrClientError::ServerError {
            code: radiobox_asr_client::Code::Cancelled,
            ..
        } => "timeout",
        AsrClientError::ServerError { .. } => "server_error",
        AsrClientError::InvalidResponse(_) => "invalid_response",
    }
}

/// Pure mapping from `RADIOBOX_ASR_FALLBACK` config to the dispatch outcome
/// when the ASR call itself failed (gRPC unreachable, timeout, server error).
/// Extracted so tests can lock the wiring without spinning up a server.
fn outcome_for_asr_error(fallback: AsrFallback, err: &AsrClientError) -> AsrOutcome {
    match fallback {
        AsrFallback::GemmaText => {
            AsrOutcome::FallThroughText("audio transcription unavailable".to_string())
        }
        AsrFallback::Error => AsrOutcome::ServeError(
            AppError::Internal {
                tool: None,
                message: format!("ASR unavailable: {err}"),
            }
            .into_response(),
        ),
    }
}

#[cfg(test)]
mod asr_fast_path_tests {
    //! Lock the ASR failure-fallback wiring. The regex/dispatch coverage
    //! that used to live here moved into the per-skill modules (each
    //! skill's `try_dispatch` is the regex surface now); this module
    //! retains only the ASR-error → AsrOutcome mapping that's the
    //! orchestrator's concern.
    use super::*;

    #[test]
    fn asr_failure_with_gemma_text_emits_placeholder_text() {
        let err = AsrClientError::Unavailable {
            url: "http://127.0.0.1:8645".to_string(),
            message: "connection refused".to_string(),
        };
        let outcome = outcome_for_asr_error(AsrFallback::GemmaText, &err);
        match outcome {
            AsrOutcome::FallThroughText(t) => {
                assert!(t.contains("transcription unavailable"));
            }
            other => panic!("expected FallThroughText, got: {}", outcome_kind(&other)),
        }
    }

    #[test]
    fn asr_failure_with_error_fallback_returns_serve_error() {
        let err = AsrClientError::Timeout { timeout_ms: 500 };
        let outcome = outcome_for_asr_error(AsrFallback::Error, &err);
        match outcome {
            AsrOutcome::ServeError(resp) => {
                assert!(resp.status().is_server_error());
            }
            other => panic!("expected ServeError, got: {}", outcome_kind(&other)),
        }
    }

    fn outcome_kind(o: &AsrOutcome) -> &'static str {
        match o {
            AsrOutcome::Transcribed(_) => "Transcribed",
            AsrOutcome::FallThroughText(_) => "FallThroughText",
            AsrOutcome::ServeError(_) => "ServeError",
        }
    }
}

#[cfg(test)]
mod transcribe_with_retry_tests {
    //! Drives a REAL `AsrClient` against a REAL in-process gRPC stub — the
    //! point of the retry-on-deadline-miss behaviour is what happens under
    //! an actual timed-out RPC, not a hand-constructed `AsrClientError`.
    //! See .scratch/archive/asr-deadline-miss-during-ollama-rewarm/README.md.
    use super::*;
    use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
    use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
    use radiobox_asr_client::AsrClient;
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;
    use tonic::{
        transport::Server, Code, Request as TonicRequest, Response as TonicResponse, Status,
    };

    const TEST_TIMEOUT_MS: u64 = 60;

    /// Stub ASR gRPC service whose behaviour depends on the call index —
    /// lets tests exercise "first attempt stalls, second answers" without
    /// touching real hardware.
    ///
    /// A "deadline miss" is simulated by returning an explicit
    /// `Code::DeadlineExceeded` status immediately, rather than by
    /// `sleep`-ing past the client's timeout and letting the real deadline
    /// race play out. That race is NOT deterministic: tonic's server
    /// unconditionally installs its own `grpc-timeout` enforcement for any
    /// request carrying that header (which `AsrClient::transcribe` always
    /// sends, using the SAME duration as the client's local
    /// `tokio::time::timeout`), so a real `sleep`-based stall becomes a
    /// genuine coin-flip between the client's local timeout firing
    /// (`AsrClientError::Timeout`) and the server's own timeout responding
    /// first (`AsrClientError::ServerError{code: Cancelled, ..}` —
    /// confirmed both by this module flaking under `cargo test` load and
    /// by matching the exact classification seen in the real 2026-07-21
    /// incident: "ASR server returned Cancelled: Timeout expired"). An
    /// explicit `DeadlineExceeded` status sidesteps that race entirely
    /// while still exercising the real `map_status` codepath end-to-end
    /// over a real RPC.
    struct ScriptedAsr {
        calls: Arc<AtomicUsize>,
        /// Call numbers (1-indexed) that return `Code::DeadlineExceeded`
        /// immediately — maps to `AsrClientError::Timeout`.
        deadline_exceeded_calls: HashSet<usize>,
        /// Call numbers (1-indexed) that return `Code::Cancelled` with the
        /// message tonic's own server-side `grpc-timeout` enforcement uses.
        /// This is the OTHER face of a deadline miss, and the one the real
        /// 2026-07-21 incident actually wore.
        cancelled_calls: HashSet<usize>,
        /// Call numbers (1-indexed) that return a generic gRPC error
        /// instead of a transcript — maps to `AsrClientError::ServerError`.
        error_calls: HashSet<usize>,
        /// Call numbers (1-indexed) that return `Code::Unavailable` — maps to
        /// `AsrClientError::Unavailable`, the code tonic reports for a failed
        /// TCP connect (the Pi's "couldn't hear you" outage shape).
        unavailable_calls: HashSet<usize>,
    }

    #[tonic::async_trait]
    impl Asr for ScriptedAsr {
        async fn transcribe(
            &self,
            _req: TonicRequest<TranscribeRequest>,
        ) -> Result<TonicResponse<TranscribeResponse>, Status> {
            let call_no = self.calls.fetch_add(1, Ordering::SeqCst) + 1;

            if self.deadline_exceeded_calls.contains(&call_no) {
                return Err(Status::new(Code::DeadlineExceeded, "stub still saturated"));
            }
            if self.cancelled_calls.contains(&call_no) {
                return Err(Status::new(Code::Cancelled, "Timeout expired"));
            }
            if self.unavailable_calls.contains(&call_no) {
                return Err(Status::new(Code::Unavailable, "tcp connect error"));
            }
            if self.error_calls.contains(&call_no) {
                return Err(Status::internal("stub server error"));
            }

            Ok(TonicResponse::new(TranscribeResponse {
                transcript: format!("call {call_no}"),
                dur_ms: 1,
                model_id: "stub".to_string(),
            }))
        }
    }

    /// Spawn a `ScriptedAsr` on a random loopback port; returns its base URL
    /// and the shared call counter.
    async fn spawn_scripted_asr(
        deadline_exceeded_calls: impl Into<HashSet<usize>>,
        error_calls: impl Into<HashSet<usize>>,
    ) -> (String, Arc<AtomicUsize>) {
        spawn_scripted_asr_full(deadline_exceeded_calls, [], error_calls, []).await
    }

    async fn spawn_scripted_asr_full(
        deadline_exceeded_calls: impl Into<HashSet<usize>>,
        cancelled_calls: impl Into<HashSet<usize>>,
        error_calls: impl Into<HashSet<usize>>,
        unavailable_calls: impl Into<HashSet<usize>>,
    ) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind asr stub");
        let addr = listener.local_addr().expect("asr stub addr");
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_server = calls.clone();
        let deadline_exceeded_calls = deadline_exceeded_calls.into();
        let cancelled_calls = cancelled_calls.into();
        let error_calls = error_calls.into();
        let unavailable_calls = unavailable_calls.into();
        tokio::spawn(async move {
            Server::builder()
                .add_service(AsrServer::new(ScriptedAsr {
                    calls: calls_for_server,
                    deadline_exceeded_calls,
                    cancelled_calls,
                    error_calls,
                    unavailable_calls,
                }))
                .serve_with_incoming(incoming)
                .await
                .expect("asr stub serve");
        });
        (format!("http://{addr}"), calls)
    }

    /// Prod incident 2026-07-21: the first attempt stalls past the deadline
    /// (Mac Studio re-warming gemma), the transcript is ready fractionally
    /// later. One retry with the same budget must rescue the turn.
    #[tokio::test]
    async fn rescues_a_deadline_miss_on_retry() {
        let (url, calls) = spawn_scripted_asr([1], []).await;
        let asr = AsrClient::new(url).expect("URL parses");

        let outcome = transcribe_with_retry(&asr, &[0; 44], "turn-rescue", TEST_TIMEOUT_MS).await;

        assert_eq!(calls.load(Ordering::SeqCst), 2, "expected exactly two RPCs");
        let resp = outcome.result.expect("second attempt should succeed");
        assert_eq!(resp.transcript, "call 2");
        assert!(
            outcome.retried_after_ms.is_some(),
            "a retry occurred; first-attempt duration must be reported"
        );
    }

    /// The common case — no contention, first attempt answers in time.
    /// Must not retry and must not report a retry happened.
    #[tokio::test]
    async fn no_retry_on_first_attempt_success() {
        let (url, calls) = spawn_scripted_asr([], []).await;
        let asr = AsrClient::new(url).expect("URL parses");

        let outcome = transcribe_with_retry(&asr, &[0; 44], "turn-ok", TEST_TIMEOUT_MS).await;

        assert_eq!(calls.load(Ordering::SeqCst), 1, "expected exactly one RPC");
        let resp = outcome.result.expect("first attempt should succeed");
        assert_eq!(resp.transcript, "call 1");
        assert!(
            outcome.retried_after_ms.is_none(),
            "no retry occurred; must not report one"
        );
    }

    /// A genuinely dead ASR: both attempts time out. Must stop at two
    /// attempts (never three) and the final error must still be a Timeout
    /// so the existing fallback mapping is unaffected.
    #[tokio::test]
    async fn both_attempts_time_out_caps_at_two_calls() {
        // Both calls return an explicit Code::DeadlineExceeded — a
        // genuinely dead ASR that never recovers.
        let (url, calls) = spawn_scripted_asr([1, 2], []).await;
        let asr = AsrClient::new(url).expect("URL parses");

        let outcome = transcribe_with_retry(&asr, &[0; 44], "turn-dead", TEST_TIMEOUT_MS).await;

        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "expected exactly two RPCs, never three"
        );
        match outcome.result {
            Err(AsrClientError::Timeout { .. }) => {}
            other => panic!("expected Timeout, got {other:?}"),
        }
        assert!(outcome.retried_after_ms.is_some());

        // Same fallback mapping as today for both configured policies.
        let err = outcome.result.unwrap_err();
        match outcome_for_asr_error(AsrFallback::Error, &err) {
            AsrOutcome::ServeError(resp) => assert!(resp.status().is_server_error()),
            other => panic!("expected ServeError, got {}", outcome_kind(&other)),
        }
        match outcome_for_asr_error(AsrFallback::GemmaText, &err) {
            AsrOutcome::FallThroughText(t) => assert!(t.contains("transcription unavailable")),
            other => panic!("expected FallThroughText, got {}", outcome_kind(&other)),
        }
    }

    /// The shape the REAL 2026-07-21 incident wore. Its recorded error was
    /// `"ASR unavailable: ASR server returned Cancelled: Timeout expired"` —
    /// which is `AsrClientError::ServerError{code: Cancelled}`, NOT
    /// `AsrClientError::Timeout`, because `map_status`
    /// (radiobox-asr-client/src/lib.rs:206-218) only maps `DeadlineExceeded`
    /// to `Timeout`.
    ///
    /// `AsrClient::transcribe` races its own `tokio::time::timeout` against a
    /// `grpc-timeout` header carrying the SAME duration, so one physical
    /// deadline miss classifies as either variant depending on which side
    /// notices first. Both are the "deadline miss" the decision says to retry;
    /// covering only `Timeout` would miss the very incident that motivated
    /// the fix.
    #[tokio::test]
    async fn rescues_a_server_side_cancelled_deadline_miss_on_retry() {
        let (url, calls) = spawn_scripted_asr_full([], [1], [], []).await;
        let asr = AsrClient::new(url).expect("URL parses");

        let outcome =
            transcribe_with_retry(&asr, &[0; 44], "turn-cancelled", TEST_TIMEOUT_MS).await;

        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "a server-side Cancelled deadline miss must be retried once"
        );
        let resp = outcome.result.expect("second attempt should succeed");
        assert_eq!(resp.transcript, "call 2");
        assert!(outcome.retried_after_ms.is_some());
    }

    /// `Cancelled` is only treated as a deadline miss; a genuinely dead ASR
    /// that keeps returning it must still cap at two attempts.
    #[tokio::test]
    async fn both_attempts_cancelled_caps_at_two_calls() {
        let (url, calls) = spawn_scripted_asr_full([], [1, 2], [], []).await;
        let asr = AsrClient::new(url).expect("URL parses");

        let outcome =
            transcribe_with_retry(&asr, &[0; 44], "turn-cancelled-dead", TEST_TIMEOUT_MS).await;

        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "expected exactly two RPCs, never three"
        );
        match outcome.result {
            Err(AsrClientError::ServerError {
                code: Code::Cancelled,
                ..
            }) => {}
            other => panic!("expected ServerError(Cancelled), got {other:?}"),
        }
    }

    /// Prod 2026-11-23: the Pi's WiFi drops, the TCP connect to the Studio
    /// fails (`Unavailable`), and the turn is lost even though the server is
    /// fine. A single transient connect failure must be retried once.
    #[tokio::test]
    async fn rescues_a_transient_unavailable_on_retry() {
        let (url, calls) = spawn_scripted_asr_full([], [], [], [1]).await;
        let asr = AsrClient::new(url).expect("URL parses");

        let outcome =
            transcribe_with_retry(&asr, &[0; 44], "turn-unavailable", TEST_TIMEOUT_MS).await;

        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "a transient Unavailable must be retried once"
        );
        let resp = outcome.result.expect("second attempt should succeed");
        assert_eq!(resp.transcript, "call 2");
        assert!(outcome.retried_after_ms.is_some());
    }

    /// A genuinely unreachable ASR keeps answering `Unavailable`: stop at two
    /// attempts and surface `Unavailable` so the fallback mapping is unchanged.
    #[tokio::test]
    async fn both_attempts_unavailable_caps_at_two_calls() {
        let (url, calls) = spawn_scripted_asr_full([], [], [], [1, 2]).await;
        let asr = AsrClient::new(url).expect("URL parses");

        let outcome =
            transcribe_with_retry(&asr, &[0; 44], "turn-unavailable-dead", TEST_TIMEOUT_MS).await;

        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "expected exactly two RPCs, never three"
        );
        match outcome.result {
            Err(AsrClientError::Unavailable { .. }) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
    }

    /// A non-timeout error (server error / gRPC status) is NOT the "deadline
    /// miss" the decision names — it must not be retried.
    #[tokio::test]
    async fn no_retry_on_non_timeout_error() {
        let (url, calls) = spawn_scripted_asr([], [1]).await;
        let asr = AsrClient::new(url).expect("URL parses");

        let outcome =
            transcribe_with_retry(&asr, &[0; 44], "turn-servererr", TEST_TIMEOUT_MS).await;

        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "a ServerError must not be retried"
        );
        match outcome.result {
            Err(AsrClientError::ServerError { .. }) => {}
            other => panic!("expected ServerError, got {other:?}"),
        }
        assert!(outcome.retried_after_ms.is_none());
    }

    fn outcome_kind(o: &AsrOutcome) -> &'static str {
        match o {
            AsrOutcome::Transcribed(_) => "Transcribed",
            AsrOutcome::FallThroughText(_) => "FallThroughText",
            AsrOutcome::ServeError(_) => "ServeError",
        }
    }
}
