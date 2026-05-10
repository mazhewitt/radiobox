## Context

The voice→audio pipeline today: satellite captures post-wake WAV → POSTs `/listen` on the orchestrator → orchestrator forwards audio to Ollama gemma via `/v1/chat/completions` (audio input) → gemma returns a tool call → orchestrator dispatches → resolver plays.

Warm-path `voice.intent` (the gemma round-trip) is **~1.8 s** as of 2026-05-10, dominated by prompt-token cost: 13 tools × ~120 tokens each + ~4900-char system prompt ≈ 2500 prompt tokens per voice turn. The cost is intrinsic to "give the LLM the full tool surface every turn"; we can't reduce it without reducing the LLM's job.

The `moonshine-asr-spike` (archived 2026-05-10) measured four ASR candidates against the existing 58-WAV UK English corpus. Result table:

| metric | Moonshine-tiny | whisper-MLX base.en | whisper-MLX small.en | SenseVoice-Small |
| --- | --- | --- | --- | --- |
| warm p50 laptop | 47.6 ms | **30.5 ms** | 90.7 ms | 54.1 ms |
| Studio (×1.25) | 59.5 ms | **38.1 ms** | 113.4 ms | 67.7 ms |
| WER | 22.05% | **8.63%** | 8.21% | 10.15% |
| closed-set misroutes | 20/34 | **13/34** (6 are pure regex gaps) | 12/34 | 18/34 |
| cold load | 150 ms | 240 ms | 240 ms | 4300 ms |

base.en is the only candidate to clear both hard thresholds (latency < 100 ms Studio, WER < 10%), and it does so with a comfortable margin on latency. Of its 13 closed-set misroutes, 6 are pure regex pattern gaps (transcript correct, current closed-set patterns don't match) and 7 are genuine model errors (homophones like four↔for, two↔too; whisper VAD eating "Hey Jarvis"; hallucination on out-of-vocabulary "Xyzzy"). The 7 model errors fall through cleanly to gemma when their transcripts don't match any closed-set pattern — they don't misroute, they just don't get the fast path.

Story A from the 2026-05-10 latency thread: stand up an ASR server on Mac Studio, regex-pre-parse transcripts for closed-set commands, dispatch directly without gemma. Spike validated the model; this proposal validates the wire.

## Goals / Non-Goals

**Goals:**
- Cut warm-path wall-clock for the ~80% of voice turns that are closed-set commands (`stop`, `pause`, `play radio N`, `set a 10 minute timer`) by skipping gemma entirely on those turns.
- Keep the gemma audio-input path as a transparent fallback when ASR is unreachable, slow, or the transcript doesn't match any closed-set pattern. No user-visible regression on flows that currently work.
- Deploy the ASR server on Mac Studio via launchd (the existing Mac Studio service shape — Ollama is already there as a launchd unit).
- Stay within the existing per-turn latency budget (`100 ms` ASR + `<5 ms` regex + `~30 ms` dispatch ≪ `1.8 s` saved).
- Make the new path observable via the existing `radiobox.span/v1` waterfall — operators can see whether each turn went fast (regex) or slow (gemma fallback) without log archaeology.

**Non-Goals:**
- Replacing gemma. Open-ended utterances ("what's playing", "search for desert island discs"), entity-resolution-required asks ("play the kitchen cabinet"), and anything not in the closed-set still go to gemma. We are skipping gemma for canonical patterns only.
- Streaming / real-time ASR. The satellite already buffers a complete post-wake WAV before posting `/listen`; we transcribe the whole file in one RPC. Streaming would help end-to-end latency but adds substantial complexity (chunked gRPC, partial-transcript handling) for a marginal win — defer until after this lands.
- Putting ASR on the Pi. The Pi already runs the wakeword model; adding ASR there would compete for CPU with wake detection and the audio bridge, and the Pi can't run MLX (no Apple silicon). The satellite stays just-a-microphone.
- Replacing the existing audio→gemma path for the fallback. ASR-fail → text→gemma is *one* fallback option; the other is to re-use the existing audio→gemma path. We support both via config (`RADIOBOX_ASR_FALLBACK`) but default to the existing audio→gemma path because that's what's currently working — no new failure modes get introduced when ASR is down.
- Training, fine-tuning, or accent-adaptation. base.en works off-the-shelf; if the misroute rate climbs in production we revisit, but we don't pre-emptively tune.
- Adding ASR to the laptop dev path. Dev runs against the prod Mac Studio over LAN (just like Ollama). If LAN is down, the audio→gemma fallback is what dev uses too.

## Decisions

### D1: Mac Studio hosts the ASR server, not the orchestrator (Pi/UTM)

The Mac Studio has the M-series silicon (MLX, ANE) and runs Ollama already; the Pi has neither. The orchestrator on the Pi/UTM stays a coordinator and adds one outbound dependency (`RADIOBOX_ASR_URL`).

**Alternative considered**: run the ASR server inside the orchestrator container on the Pi using whisper.cpp (CPU-only). Rejected — the spike numbers (30 ms on M4 Pro) are MLX/Metal-accelerated; whisper.cpp on the Pi 5 ARM CPU would be ~10-20× slower, blowing the latency budget. The whole point of the spike was to find an ASR that fits the budget; abandoning the hardware that makes it fit defeats the exercise.

**Alternative considered**: run on the laptop in dev, Mac Studio in prod. Rejected — dev already targets prod Ollama on Mac Studio over LAN (per `project_dev_ollama_local.md` actually says target `127.0.0.1:11434` for dev — so laptop Ollama in dev). For ASR we'd need a laptop binary too, doubling deployment surface for a feature where dev cycles are fine going over LAN. Decision: dev points `RADIOBOX_ASR_URL` at the Mac Studio (one network hop, ~1 ms LAN); if Mac Studio is down, the `gemma_audio` fallback handles it.

### D2: Rust + tonic gRPC for the wire

The orchestrator is Rust; HTTP/JSON or gRPC are both viable. gRPC chosen because:
- Binary protocol → no JSON overhead on a 200 KB audio payload (WAV bytes get sent raw as `bytes`)
- Generated stubs on both sides → no hand-written serde structs that drift
- Streaming-ready → if we add streaming ASR later, gRPC supports it without a wire change
- The orchestrator already uses `prost` for Quadlet-related work, so there's no new dep there; only `tonic` is new

**Alternative considered**: HTTP/JSON with base64 audio. Rejected — base64 adds 33% to the payload size, JSON parse adds CPU on both ends, and we'd be re-inventing what gRPC gives for free.

**Alternative considered**: Unix socket / stdio (subprocess). Rejected — Mac Studio and Pi/UTM are different hosts; we need network anyway.

### D3: `whisper-rs` (whisper.cpp FFI) in-process, Metal + CoreML features

**Decision (post-probe, 2026-05-10):** the ASR server links `whisper-rs` v0.16 directly. It's a Rust crate wrapping `whisper.cpp` via in-process FFI with feature flags for `metal` and `coreml`. No subprocess, no Python, no Swift toolchain — single Rust binary, Metal/ANE accelerated.

**What the probe ruled out:**

- **Path A (`mlx-rs` direct, originally preferred)**: rejected. `mlx-rs` v0.25.3 is a numerical / NN-primitive framework (transformer layers, attention, FFT, conv2d, safetensors loader) but ships **no whisper API and no public Rust port of whisper exists**. Building Path A would mean porting Whisper's encoder/decoder + mel-spec frontend from PyTorch to mlx-rs ourselves — multi-day work, well outside the 1-hour gate. The closest precedent (`qwen3-asr-rs`) shows it's possible but is bespoke per-model.
- **Path B (Swift sidecar via WhisperKit)**: viable but unnecessary. Adds Swift toolchain, subprocess IPC, and an extra build artefact. `whisper-rs` covers the same ground without leaving Rust.
- **Original Path C (whisper.cpp Metal *subprocess*)**: superseded. The subprocess framing was conservative — `whisper-rs` provides the same backend in-process, with no IPC.

**What that means for the model:** we deploy `ggml-base.en.bin` (whisper.cpp's GGML serialisation) instead of the MLX safetensors the spike validated. Same underlying OpenAI base.en weights, so WER is expected to match the spike's 8.63% (task 8.3 catches any regression). Latency target: ~50 ms (per design budget); the spike's 30 ms with mlx-whisper is the floor, the 100 ms Studio budget is the ceiling.

**Why this is now a one-path decision:** the probe gave us the data the original three-path plan lacked. With `whisper-rs` mature and Metal/CoreML enabled at the crate level, there's no remaining branch to defer. The interface from the orchestrator's perspective is unchanged — gRPC `Transcribe(audio)` returns a transcript regardless of the FFI behind it.

Implementation notes: `crates/radiobox-asr-server/IMPL_NOTES.md`.

### D4: Regex pre-parser is a single module, not a chain of handlers

`crates/radiobox-orchestrator/src/intent_regex.rs` exposes one function:

```rust
pub fn match_command(transcript: &str) -> Option<Command>
```

It runs a fixed list of regex patterns in order; first match wins; no match returns `None` and the orchestrator falls back to gemma. The patterns and their `Command` mappings live in one file as a single `static PATTERNS: &[(&str, fn(...) -> Command)]` table. ~30 entries covering:

- `stop` / `pause` / `resume` → `PlaybackControl(Stop|Pause|Resume)`
- `play radio (one|two|three|four|...|six music|asian network|world service|...)` → `PlayLiveRadio(<canonical_id>)`
- `set a (\d+|one|two|...|an?)\s*(minute|hour|second)\s*timer` → `StartTimer(secs)`
- `cancel (the )?timer` / `pause (the )?timer` / `resume (the )?timer` → corresponding timer tools
- `extend (the )?timer (by )?<duration>` → `ExtendTimer(secs)`
- `stop everything` → `StopEverything`

Plus the 6 hardenings the spike identified: `i want to listen to <station>`, `put the world service on`, word-form station numbers (`radio four`), prefix variants (`bbc radio 4`).

**Programme play deliberately omitted.** Earlier drafts of D4 included a `play (the )?(news|pm|today|in our time|...)` regex for canonical programmes (small whitelist). Dropped during implementation (task 5.3): programme names are open-ended, the spike's gap analysis didn't flag programmes, and a "small whitelist" creates maintenance churn for very little win. Programmes stay on the gemma path.

**Why not parser combinators / a proper grammar?** YAGNI. 30 regex entries are readable, debuggable, and fast. A parser would be more elegant and would also be 5× the LOC. If we ever need composability ("turn on radio 4 and set a 10 minute timer") we re-evaluate — that compound shape is currently a gemma case.

**Why not the existing `radiobox-common` tool schemas?** The schemas describe the LLM's view ("here are the tools, pick one"); the regex describes the inverse ("here are the canonical phrases for each tool, pick a tool"). Different direction, different concerns. Forcing them to share a module would couple two things that change for different reasons.

### D5: Audio→gemma stays as the fallback when ASR is unreachable

When the gRPC call to the ASR server fails (timeout, connection refused, server returned error), the orchestrator falls back to the existing audio→gemma path with the original WAV. The `RADIOBOX_ASR_FALLBACK` env var picks the fallback shape:

- `gemma_audio` (default): keep the existing audio→gemma path. Zero behavioral change vs today when ASR is down.
- `gemma_text`: send a placeholder text to gemma (e.g. "audio transcription unavailable, please try again"). Wrong answer for prod, useful for diagnosing whether audio→gemma is itself the bottleneck.
- `error`: return a 503 to the satellite. Useful only for tests that assert ASR is required.

Default = `gemma_audio` because the safest deploy is "if ASR is down, behave exactly like today".

### D6: LaunchDaemon on Mac Studio, deployed via Ansible (new `mac_studios` group)

Mac Studio currently runs Ollama as a launchd unit. The ASR server gets its own plist, its own log path, its own PID — independent services that share a host. **LaunchDaemon, not LaunchAgent**: the Mac Studio is headless infrastructure; ASR availability must not depend on a user being logged in. LaunchDaemon runs as root from boot, regardless of session state. Plist lives at `/Library/LaunchDaemons/co.radiobox.asr-server.plist` with `RunAtLoad=true` and `KeepAlive=true`.

**Deployment is Ansible-driven, not script-driven.** The original "rsync + script" framing was rejected during section-9 planning — it works once but doesn't scale to "Pi and Mac Studio both kept current by the same operator workflow". A new Ansible group `mac_studios` (containing one host: `MazdasMacStudio`) gets a dedicated role `macstudio_asr_server` that:

1. Installs the cross-built `aarch64-apple-darwin` binary at `/usr/local/bin/radiobox-asr-server` (idempotent — re-rsynced only when the local hash changes).
2. Installs the GGML model file at `/usr/local/var/radiobox/models/ggml-base.en.bin` (downloaded once, checksum-verified on every run).
3. Templates the LaunchDaemon plist with the bind addr, model path, and log paths.
4. On any change, runs `launchctl bootout system/co.radiobox.asr-server` then `launchctl bootstrap system /Library/LaunchDaemons/co.radiobox.asr-server.plist` (modern launchctl; the old `unload`/`load` is deprecated).
5. Health-checks by waiting for the bound port to accept TCP — fails the play if it doesn't come up.

**Sudoers fragment** (one-time bootstrap, also Ansible-managed): grants `NOPASSWD` for `/bin/launchctl` and the install paths so `make deploy-macstudio` is non-interactive. Same shape as the Pi has for `systemctl`.

**Why not bundle with Ollama?** Different lifecycles (Ollama loads a 3GB model and is sensitive to OOM; ASR loads a ~150MB model and is CPU-bound). Different toolchains (Ollama is Go; ASR is Rust). Different restart policies on crash. Bundling adds nothing and couples failure modes.

**Why not Quadlet/Podman like the Pi?** Mac Studio doesn't run Podman (per `reference_mac_studio.md` — Ollama itself runs as a launchd unit, not a container). Adding Podman to Mac Studio is a bigger infrastructure shift than landing the actual ASR server. We follow the existing macOS convention: launchd + Ansible.

**Why not run Ansible directly on the Mac Studio (push from controller, target macOS)?** That *is* the plan — Ansible's `become: true` works fine over SSH against macOS hosts; the role is pure shell + `command`/`copy`/`template` tasks (no Linux-specific modules). The laptop runs the playbook via `make deploy-macstudio`, exactly mirroring `make deploy-pi` / `make deploy-utm`.

### D7: New observability spans, not a span-attribute extension

The existing `voice.intent` span captures the gemma round-trip. The new path bypasses gemma, so emitting `voice.intent` on the regex-match path would be misleading. Add two new orchestrator stages:

- `voice.asr` — covers the gRPC `Transcribe` call. `attrs.dur_ms` and `attrs.transcript_len` (no transcript text, per the existing "no PII in attrs" rule). Emitted on every `/listen` regardless of whether the regex matches.
- `voice.regex_match` — covers the regex pre-parser run. `attrs.matched: bool`, `attrs.tool: <name|"none">`. Cheap (~µs); emitted on every `/listen` after `voice.asr`.

`voice.intent` is then emitted only on the gemma-fallback path (when `voice.regex_match.matched = false` or when ASR fails entirely and we go to audio→gemma).

The waterfall script (`scripts/latency-waterfall.py`) needs no changes — it discovers stage names from the spans.

### D8: Three-step delivery (server → client → wire-in) like concurrent-canned-confirm

Step A: build and deploy `radiobox-asr-server`. Verify with `grpcurl` that it transcribes correctly. No orchestrator changes.

Step B: build `radiobox-asr-client` crate. Wire one integration test that calls a running ASR server (skipped if `RADIOBOX_ASR_URL` unset). No orchestrator behavioral changes.

Step C: wire the new path into `/listen`. Default `RADIOBOX_ASR_ENABLED=false` so the deploy is a no-op until explicitly flipped. Flip it on per-environment.

This shape lets us land Step A and Step B independently and roll back Step C without touching the deployed binary.

## Risks / Trade-offs

- **[Realised, mitigated 2026-05-10]** `mlx-rs` ships no whisper API. The 1-hour probe (task 1) confirmed this; pivoted to `whisper-rs` (whisper.cpp FFI, Metal + CoreML) per D3. WER and latency targets both validated post-pivot (task 3.1: 43 ms warm p50 on M4 Pro).
- **[Risk]** Mac Studio launchd unit doesn't auto-restart on crash, leaving the orchestrator without ASR. → **Mitigation**: launchd plist sets `KeepAlive=true` and `RunAtLoad=true`. Document the recovery path. The fallback (`gemma_audio`) means orchestrator keeps working anyway; ASR going down is a latency regression, not an outage.
- **[Risk]** gRPC adds a network hop on every voice turn. LAN RTT is ~1 ms but if Mac Studio is overloaded, hop time could spike. → **Mitigation**: client-side timeout (default 500 ms) bounds the worst case. On timeout, fall back to gemma. The `voice.asr.ok=false` span makes the failure visible in the waterfall.
- **[Risk]** Regex pre-parser misroutes a closed-set utterance to the wrong tool (e.g. matches "stop the timer" as `PlaybackControl(Stop)` instead of `CancelTimer`). → **Mitigation**: the regex order matters — timer-specific patterns are checked before bare playback-control patterns. The `intent_regex.rs` test suite includes an adversarial corpus of phrases that *should not* match the simpler patterns. The existing 58-WAV eval corpus is the integration check.
- **[Risk]** ASR transcript misses a word that the regex needs (e.g. drops "the" or punctuation). → **Mitigation**: regex patterns are written to be tolerant — `(?:the\s+)?`, optional punctuation, lowercase comparison. The spike's misroute analysis showed exactly which tolerances we need.
- **[Risk]** Adding ASR latency on every turn even when the regex misses (= every gemma-path turn now also pays the 40 ms ASR cost). → **Mitigation**: 40 ms vs 1800 ms gemma is noise. We could skip ASR on first-byte and run audio→gemma directly when we know we'll fall back, but that requires a classifier we don't have. Pay the 40 ms; it's invisible to humans.
- **[Trade-off]** The closed-set patterns are hard-coded in Rust, not configurable. Adding a new station alias requires a code change. → **Resolution**: this is a feature. Configurability would mean every new alias is a deploy. The cost of a code change for a new station is low (single-file edit + unit test); the benefit of pinning the closed set in code is that the regex is auditable and the test suite enforces no-drift.
- **[Trade-off]** Two dispatch paths (regex and gemma) means two places that "decide what tool to call". → **Resolution**: the existing requirement "Refusal-resistance is the prompt's responsibility" is preserved — the regex is NOT a fallback for gemma refusals. The directionality is clean: ASR transcript first goes to regex; if no match, goes to gemma. Gemma never sees the regex's output and the regex never sees gemma's output. The tests assert this directionality.
