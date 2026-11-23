//! Integration test for the background inference-warmth loop that keeps
//! the Mac Studio gemma + whisper ASR services resident.
//!
//! Verifies the properties the cold-start incident requires:
//!   * gemma is warmed at startup (first tick fires immediately) via
//!     Ollama's native `/api/chat`, carrying the configured `keep_alive`
//!     and `think: false` (cheap load, no reasoning) — so a once-resident
//!     model stays loaded and each subsequent tick is a no-op (task 2.4);
//!   * the loop is *recurring*, not boot-only — a later tick fires so a
//!     Mac Studio service started after the orchestrator recovers;
//!   * every tick is *non-fatal* — an unreachable ASR server is logged and
//!     ignored, and the gemma warm keeps happening on the next tick.
//!
//! See `voice-reliability-cold-start` design D1/D2 and tasks 2.1–2.4.

use axum::{routing::post, Json, Router};
use radiobox_asr_client::AsrClient;
use radiobox_orchestrator::server::warm_inference_services;
use radiobox_voice::ollama::WarmPrefix;
use radiobox_voice::VoiceConfig;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[tokio::test(flavor = "multi_thread")]
async fn warm_loop_warms_gemma_at_startup_recurs_and_tolerates_unreachable_asr() {
    // Mock Ollama: counts hits to /api/chat and captures the last body so
    // we can assert the warmup shape. ASR is pointed at an unbound port so
    // its warm always errors — proving the tick is non-fatal.
    let captured: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let tracked = captured.clone();
    let hit_count = Arc::new(AtomicUsize::new(0));
    let count_clone = hit_count.clone();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = Router::new().route(
        "/api/chat",
        post(move |Json(body): Json<Value>| {
            let tracked = tracked.clone();
            let count_clone = count_clone.clone();
            async move {
                count_clone.fetch_add(1, Ordering::SeqCst);
                *tracked.lock().unwrap() = Some(body);
                Json(json!({
                    "message": { "role": "assistant", "content": "ok" },
                    "done": true,
                    "done_reason": "stop"
                }))
            }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let cfg = VoiceConfig {
        ollama_base_url: format!("http://{}", addr),
        model: "gemma4:e4b".to_string(),
        keep_alive: "24h".to_string(),
        request_timeout_secs: 5,
    };
    // Unbound port → every ASR warm errors (Unavailable). The loop must
    // log and carry on warming gemma regardless.
    let asr = Arc::new(AsrClient::new("http://127.0.0.1:1").expect("URL parses"));

    // Short interval so we observe multiple ticks quickly. The loop runs
    // forever, so spawn-and-abort rather than awaiting it.
    let handle = tokio::spawn(warm_inference_services(
        cfg,
        asr,
        Duration::from_millis(100),
        None,
    ));

    // Recurring: expect at least 2 gemma warms within a few intervals
    // (first tick is immediate). If the loop were boot-only or died on the
    // ASR error, we'd never reach 2.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if hit_count.load(Ordering::SeqCst) >= 2 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("gemma should be warmed on at least two ticks (recurring + non-fatal)");

    handle.abort();

    let body = captured.lock().unwrap().clone().expect("server got a body");
    assert_eq!(body["model"], json!("gemma4:e4b"));
    // keep_alive forwarded → once resident, ticks are no-ops (task 2.4).
    assert_eq!(body["keep_alive"], json!("24h"));
    assert_eq!(body["stream"], json!(false));
    // `think: false` — cheap load, not a routing decision.
    assert_eq!(body["think"], json!(false));
}

/// The warm tick must carry the REAL aggregator prefix (system prompt +
/// tool schemas), not a bare "ping": on the M1 Max Mac Studio gemma
/// prefills at ~700 tok/s, so the ~9.7k-token aggregator prompt cold takes
/// ~14 s and blows the intent deadline (three spoken `ollama_unreachable`
/// failures on 2026-09-15). Only a warm whose prefix matches keeps the
/// runner's prefix cache holding those tokens between turns.
#[tokio::test(flavor = "multi_thread")]
async fn warm_loop_sends_the_aggregator_prefix_so_the_kv_cache_stays_hot() {
    let captured: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let tracked = captured.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = Router::new().route(
        "/api/chat",
        post(move |Json(body): Json<Value>| {
            let tracked = tracked.clone();
            async move {
                *tracked.lock().unwrap() = Some(body);
                Json(json!({
                    "message": { "role": "assistant", "content": "ok" },
                    "done": true,
                    "done_reason": "stop"
                }))
            }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let cfg = VoiceConfig {
        ollama_base_url: format!("http://{}", addr),
        model: "gemma4:e4b".to_string(),
        keep_alive: "24h".to_string(),
        request_timeout_secs: 5,
    };
    let asr = Arc::new(AsrClient::new("http://127.0.0.1:1").expect("URL parses"));
    let tools = vec![json!({
        "type": "function",
        "function": { "name": "play_bbc", "parameters": { "type": "object" } }
    })];
    let prefix = WarmPrefix {
        system_prompt: "AGGREGATOR SYSTEM PROMPT".to_string(),
        tools: tools.clone(),
    };

    let handle = tokio::spawn(warm_inference_services(
        cfg,
        asr,
        Duration::from_millis(100),
        Some(Arc::new(prefix)),
    ));
    tokio::time::timeout(Duration::from_secs(5), async {
        while captured.lock().unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("gemma warm should fire at startup");
    handle.abort();

    let body = captured.lock().unwrap().clone().expect("server got a body");
    // Same request shape as `ollama::chat` up to the user turn, so the
    // rendered template prefix is byte-identical and the cache matches.
    assert_eq!(body["messages"][0]["role"], json!("system"));
    assert_eq!(
        body["messages"][0]["content"],
        json!("AGGREGATOR SYSTEM PROMPT")
    );
    assert_eq!(body["tools"], json!(tools));
    assert_eq!(body["think"], json!(false));
    assert_eq!(body["keep_alive"], json!("24h"));
    // One token: we want the prefill, not an answer.
    assert_eq!(body["options"]["num_predict"], json!(1));
}

/// Records every tracing event as `(level, message)` so a test can assert
/// the warm loop logged its failures at warn.
#[derive(Clone, Default)]
struct LogCapture(Arc<Mutex<Vec<(tracing::Level, String)>>>);

impl LogCapture {
    fn count(&self, level: tracing::Level, message: &str) -> usize {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|(l, m)| *l == level && m == message)
            .count()
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for LogCapture {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        struct Message(String);
        impl tracing::field::Visit for Message {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.0 = format!("{value:?}");
                }
            }
        }
        let mut message = Message(String::new());
        event.record(&mut message);
        self.0
            .lock()
            .unwrap()
            .push((*event.metadata().level(), message.0));
    }
}

/// Install `capture` as this thread's subscriber. The tests run on a
/// current-thread runtime, so the spawned warm loop logs into it too.
fn capture_logs(capture: &LogCapture) -> tracing::subscriber::DefaultGuard {
    use tracing_subscriber::layer::SubscriberExt;
    tracing::subscriber::set_default(tracing_subscriber::registry().with(capture.clone()))
}

/// Claim a free port and release it: nothing listens there until a stub
/// binds it again, so connecting is refused (service unreachable).
fn unreachable_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind probe listener");
    let port = listener.local_addr().expect("probe listener addr").port();
    drop(listener);
    port
}

/// Poll `condition` until it holds, failing the test after a deadline.
async fn wait_until(what: &str, condition: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(30), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for: {what}"));
}

fn gemma_config(ollama_port: u16) -> VoiceConfig {
    VoiceConfig {
        ollama_base_url: format!("http://127.0.0.1:{ollama_port}"),
        model: "gemma4:e4b".to_string(),
        keep_alive: "24h".to_string(),
        request_timeout_secs: 5,
    }
}

fn intent_tools() -> Vec<Value> {
    vec![json!({
        "type": "function",
        "function": { "name": "play_bbc", "parameters": { "type": "object" } }
    })]
}

/// A user's intent call, through the same `ollama::chat` the voice turn uses.
async fn user_intent_call(cfg: &VoiceConfig) -> radiobox_voice::tools::ToolCall {
    radiobox_voice::ollama::chat(
        &radiobox_voice::Input::text("play radio four"),
        cfg,
        "AGGREGATOR SYSTEM PROMPT",
        &intent_tools(),
        false,
    )
    .await
    .expect("user intent call is served")
}

/// One request seen by [`OllamaStub`], and whether its model was already
/// resident when it arrived (served warm, no cold load paid).
#[derive(Clone)]
struct OllamaHit {
    body: Value,
    served_warm: bool,
}

/// An Ollama that can be started late. Like the real one, a request with a
/// non-zero `keep_alive` leaves its model resident, so the next request
/// for that model is served warm.
#[derive(Clone, Default)]
struct OllamaStub {
    resident: Arc<Mutex<Option<String>>>,
    hits: Arc<Mutex<Vec<OllamaHit>>>,
}

impl OllamaStub {
    async fn start(port: u16) -> Self {
        let stub = Self::default();
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .expect("bind the late-started Ollama port");
        let state = stub.clone();
        let router = Router::new().route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let state = state.clone();
                async move { state.serve(body) }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        stub
    }

    fn serve(&self, body: Value) -> Json<Value> {
        let model = body["model"].as_str().unwrap_or_default().to_string();
        let served_warm = {
            let mut resident = self.resident.lock().unwrap();
            let served_warm = resident.as_deref() == Some(model.as_str());
            if body["keep_alive"].as_str().is_some_and(|k| k != "0") {
                *resident = Some(model);
            }
            served_warm
        };
        self.hits.lock().unwrap().push(OllamaHit { body, served_warm });
        Json(json!({
            "message": {
                "role": "assistant",
                "content": "",
                "tool_calls": [{ "function": { "name": "play_bbc", "arguments": {} } }]
            },
            "done": true,
            "done_reason": "stop"
        }))
    }

    fn resident_model(&self) -> Option<String> {
        self.resident.lock().unwrap().clone()
    }

    fn user_hit(&self) -> OllamaHit {
        self.hits
            .lock()
            .unwrap()
            .iter()
            .find(|hit| hit.body["messages"][1]["content"] == json!("play radio four"))
            .cloned()
            .expect("the user intent call reached Ollama")
    }
}

/// One transcription seen by [`AsrStub`], and whether the whisper server
/// had already run a transcription (its first-call cost already paid).
#[derive(Clone)]
struct AsrHit {
    turn_id: String,
    served_warm: bool,
}

/// An in-process ASR gRPC server that can be started late.
#[derive(Clone, Default)]
struct AsrStub {
    hits: Arc<Mutex<Vec<AsrHit>>>,
}

#[tonic::async_trait]
impl radiobox_asr_client::proto::asr_server::Asr for AsrStub {
    async fn transcribe(
        &self,
        request: tonic::Request<radiobox_asr_client::proto::TranscribeRequest>,
    ) -> Result<tonic::Response<radiobox_asr_client::TranscribeResponse>, tonic::Status> {
        let mut hits = self.hits.lock().unwrap();
        let served_warm = !hits.is_empty();
        hits.push(AsrHit {
            turn_id: request.into_inner().turn_id,
            served_warm,
        });
        Ok(tonic::Response::new(radiobox_asr_client::TranscribeResponse {
            transcript: "play radio four".to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

impl AsrStub {
    async fn start(port: u16) -> Self {
        let stub = Self::default();
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .expect("bind the late-started ASR port");
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        let service = radiobox_asr_client::proto::asr_server::AsrServer::new(stub.clone());
        tokio::spawn(async move {
            tonic::transport::Server::builder()
                .add_service(service)
                .serve_with_incoming(incoming)
                .await
                .unwrap()
        });
        stub
    }

    fn user_hit(&self, turn_id: &str) -> AsrHit {
        self.hits
            .lock()
            .unwrap()
            .iter()
            .find(|hit| hit.turn_id == turn_id)
            .cloned()
            .expect("the user transcription reached the ASR server")
    }
}

/// A user's transcription, on the `AsrClient` the warm loop also uses.
async fn user_transcription(asr: &AsrClient) -> String {
    asr.transcribe(&radiobox_asr_client::warmup_wav(), "user-turn-1", 5_000)
        .await
        .expect("user transcription is served")
        .transcript
}

// spec: inference-warmth/unreachable-service-does-not-crash-the-warm-loop
#[tokio::test(flavor = "current_thread")]
async fn unreachable_services_are_logged_at_warn_retried_and_leave_user_requests_unaffected() {
    let logs = LogCapture::default();
    let _guard = capture_logs(&logs);

    // Both Mac Studio services unreachable. The AsrClient is shared with
    // user turns, as run_server shares `state.asr` with the warm loop.
    let ollama_port = unreachable_port();
    let asr_port = unreachable_port();
    let cfg = gemma_config(ollama_port);
    let asr = Arc::new(AsrClient::new(format!("http://127.0.0.1:{asr_port}")).expect("URL parses"));
    let handle = tokio::spawn(warm_inference_services(
        cfg.clone(),
        asr.clone(),
        Duration::from_millis(50),
        None,
    ));

    // Every failure is logged at warn, and the loop retries on later ticks.
    wait_until("two warn-level failures of each service", || {
        logs.count(tracing::Level::WARN, "Ollama warmup failed") >= 2
            && logs.count(tracing::Level::WARN, "ASR warmup failed") >= 2
    })
    .await;
    assert!(!handle.is_finished(), "warm loop must not terminate on failures");

    // While every ASR warm keeps failing, a user intent call is served.
    let _ollama = OllamaStub::start(ollama_port).await;
    let asr_failures = logs.count(tracing::Level::WARN, "ASR warmup failed");
    assert_eq!(user_intent_call(&cfg).await.name, "play_bbc");
    wait_until("another ASR warm retry after the user call", || {
        logs.count(tracing::Level::WARN, "ASR warmup failed") > asr_failures
    })
    .await;
    assert!(!handle.is_finished());

    // The failed warms left the shared ASR client usable: a user
    // transcription on it is served as soon as the server is reachable.
    let asr_server = AsrStub::start(asr_port).await;
    assert_eq!(user_transcription(&asr).await, "play radio four");
    asr_server.user_hit("user-turn-1");
    assert!(!handle.is_finished());
    handle.abort();
}

// spec: inference-warmth/warm-recurs-so-a-late-started-service-recovers
#[tokio::test(flavor = "current_thread")]
async fn late_started_services_are_warmed_by_a_later_tick_so_the_next_command_is_served_warm() {
    let logs = LogCapture::default();
    let _guard = capture_logs(&logs);

    // Neither Mac Studio service is running when the orchestrator starts.
    let ollama_port = unreachable_port();
    let asr_port = unreachable_port();
    let cfg = gemma_config(ollama_port);
    let asr = Arc::new(AsrClient::new(format!("http://127.0.0.1:{asr_port}")).expect("URL parses"));
    let handle = tokio::spawn(warm_inference_services(
        cfg.clone(),
        asr.clone(),
        Duration::from_millis(50),
        None,
    ));
    wait_until("the startup warm to find both services unreachable", || {
        logs.count(tracing::Level::WARN, "Ollama warmup failed") >= 1
            && logs.count(tracing::Level::WARN, "ASR warmup failed") >= 1
    })
    .await;

    // Both are launched later (e.g. by hand after a Mac Studio reboot).
    let ollama = OllamaStub::start(ollama_port).await;
    let asr_server = AsrStub::start(asr_port).await;

    // A subsequent recurring tick warms them; the model is now resident.
    wait_until("a later tick to warm both late-started services", || {
        logs.count(tracing::Level::INFO, "Ollama warmup complete") >= 1
            && logs.count(tracing::Level::INFO, "ASR warmup complete") >= 1
    })
    .await;
    handle.abort();
    assert_eq!(ollama.resident_model().as_deref(), Some("gemma4:e4b"));

    // The next user command is served warm: neither call is the one that
    // pays the cold load.
    assert_eq!(user_intent_call(&cfg).await.name, "play_bbc");
    assert!(ollama.user_hit().served_warm, "intent call paid the cold model load");
    assert_eq!(user_transcription(&asr).await, "play radio four");
    assert!(
        asr_server.user_hit("user-turn-1").served_warm,
        "transcription paid the cold first call"
    );
}
