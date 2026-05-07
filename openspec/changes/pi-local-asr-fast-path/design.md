## Context

The wake-to-audio path today: OpenWakeWord on the Pi triggers a fixed 4000ms post-wake capture window ([satellite/src/wakeword.py:43](../../../satellite/src/wakeword.py)), POSTs the WAV to `/listen` on the orchestrator, which forwards to `gemma4:e4b` audio mode via Ollama on the Mac Studio. Gemma returns a tool call. Resolver plays.

Baseline measurements (`radiobox.span/v1`, 20 real wake turns, 2026-05-06): `voice.intent` is 2000–2200ms warm and 7500–10300ms cold. Cold-path was caused by Ollama keep_alive expiry — papered over by `keep_alive: "24h"` but the warm 2s gap remains. The next planned mitigation was a Piper "Sure…" thinking phrase to mask the gap; this change removes the gap instead.

In practice almost every spoken command is drawn from a closed set the system already encodes: ten BBC live stations (canonicalised in `radiobox-common`) and four playback verbs ("stop", "pause", "louder", "softer"). The multimodal LLM is doing pattern-matching that a regex would do in microseconds, plus paying the cost of an audio encoder forward pass on every turn.

Constraints inherited from the platform and earlier slices:
- No new container — the satellite is already heavy with OpenWakeWord; adding a second Python service to run ASR doubles the lifecycle surface for no win.
- No new LAN dependencies — the fast path must work when Ollama is unreachable; the slow paths still need it.
- No MCP tool surface or resolver contract changes — fast and slow paths must produce identical tool calls.
- Pre-production: no backward-compat shims for the wakeword → orchestrator wire format.
- Hardware: Pi5 16GB CPU-only (no AI HAT). ReSpeaker XVF3800 (XMOS-DSP, hardware AEC) ordered for far-field input.
- Observability: every turn must continue to emit `radiobox.span/v1` with `turn_id` propagated by `X-Radiobox-Turn`.

This design lays out a four-tier escalation that makes most utterances stay on the Pi, sends a transcript hint along even when audio still has to go to Gemma, and keeps today's audio-only path as a strict-crash fallback.

## Goals / Non-Goals

**Goals:**
- Sub-1.5s wake-to-audio for the closed-set commands ("Hey Jarvis play Radio 4", "stop") in steady state — no Ollama dependency on this path.
- Eliminate the cold-start cliff for closed-set commands entirely (no Mac Studio reachability required).
- Improve robustness on the slow path by sending Moonshine's transcript alongside the audio when the LLM is involved — expected side effect: suppression of the [silent-refusal failure mode](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_voice_audio_refusal.md).
- Replace the fixed 4000ms capture window with VAD endpointing so short commands ("stop") finalise in ~700ms instead of 4000ms.
- Keep all four tiers observable via `radiobox.span/v1` and a `rank_path` enum so we can measure tier-mix in production and decide later whether/when to retire individual tiers.
- Single source of truth for station/verb names: the existing `radiobox-common` Rust tables, with a generated JSON manifest the Python satellite consumes.

**Non-Goals:**
- Retiring the multimodal Gemma path. It's still the canonical handler for on-demand programmes, accents/noise that defeat the regex grammar, and any free-form utterance.
- Replacing OpenWakeWord. Wake detection is unchanged.
- Streaming ASR while the user is still speaking. The streaming-partial-match optimisation is interesting but compounds VAD complexity; defer.
- Per-token confidence-driven barge-in. We use whole-utterance confidence at most.
- Touching content tiers, VPN, resolver, MCP tool surface, or playback contract.
- New tools or schema changes. The fast path produces the same `play_live_radio` / `playback_control` tool calls today's slow path produces.
- Changing the on-demand candidate ranker (Slice 2 / `on-demand-candidate-ranking` archived change). Programme resolution still goes through it.

## Decisions

### Decision 1: Run Moonshine Tiny on the Pi inside the existing `radiobox-wakeword` container

Moonshine Tiny ONNX is loaded once at process start in `radiobox-wakeword`, warmed with a dummy inference, and reused for every post-wake utterance.

**Alternatives considered:**
- Run ASR in the orchestrator container on the VM. Rejected: requires shipping the WAV across the LAN before transcribing, removes the "fast path doesn't need Ollama" property indirectly (the orchestrator is itself on the VM, but the Pi → VM hop is still the latency surface we're trying to compress), and means the satellite still sends bulk audio for every turn. The Pi-local property is what makes the fast path genuinely independent.
- Spawn a separate `radiobox-asr` Quadlet container on the Pi. Rejected: adds a second Python lifecycle (uv lock, ONNX runtime version, restart ordering) for no architectural benefit. OpenWakeWord and Moonshine share Python and ONNX runtime; they belong in the same process.
- Run Moonshine Tiny on a Hailo-8L AI HAT. Rejected: shaves ~50ms at most (Pi5 CPU is already sub-400ms for the Tiny variant), adds £80 of hardware and a second deploy variant, and Moonshine ONNX doesn't have a Hailo build path today.

**Why this:** keeps the satellite as a single service with one set of model assets, runs ASR exactly where the audio originates (no network hop for the bulk payload), and keeps the fast path independent of any LAN host.

### Decision 2: Source of truth for station/verb grammar is `radiobox-common`; Python consumes a generated JSON manifest

The Rust crate `radiobox-common` already contains the canonical station-name → ID and verb tables (used by the existing voice layer for entity resolution). Add a `cargo run --bin emit-grammar-manifest` that writes `satellite/assets/grammar-manifest.json` (committed to the repo, not built at deploy time). The satellite's `grammar.py` consumes this manifest at process start.

```json
{
  "stations": [
    { "id": "bbc_radio_fourfm", "names": ["radio 4", "radio four", "BBC Radio 4", ...] },
    ...
  ],
  "verbs": {
    "play":  { "tool": "play_live_radio",   "needs": "station" },
    "stop":  { "tool": "playback_control",  "params": { "action": "stop" } },
    "pause": { "tool": "playback_control",  "params": { "action": "pause" } },
    ...
  }
}
```

CI asserts the manifest is up to date with the Rust source by re-running the emit step and diffing.

**Alternatives considered:**
- Hand-write the Python grammar. Rejected: drift between the two NLU paths is the obvious failure mode; a station added to Rust must reach the satellite or the fast path silently misses it.
- Have the satellite call the orchestrator at boot for the manifest. Rejected: adds a boot-time LAN dependency, and this data changes ~never.
- Generate the Python from the Rust at build time via a build script. Rejected: less inspectable; checking the JSON in is one less moving part and trivially diffable in PRs.

**Why this:** the Rust tables are already the source of truth; the manifest is a thin export. CI catches drift at PR time, not at runtime.

### Decision 3: Four-tier escalation, with Tiers 1–3 always available when Moonshine is up

```
Tier 1: regex match on confident transcript        → /dispatch
Tier 2: confident transcript, no regex match       → /listen/text  (text-only Gemma)
Tier 3: low-confidence transcript                  → /listen + transcript  (multimodal + hint)
        OR Tier 2 returned null/refusal
Tier 4: Moonshine unavailable / VAD never endpoints → /listen  (today's path)
```

Routing decision lives on the Pi (the satellite knows transcript confidence, regex outcome, and whether Moonshine is healthy). Tier 2 → Tier 3 escalation is decided by the orchestrator, since it's the one observing the LLM's output (or by the satellite if Moonshine confidence already crossed the threshold up front).

**Alternatives considered:**
- Two-tier (fast / slow), where slow is always audio + transcript multimodal. Rejected: gives up a meaningful latency win — text-only Gemma is materially faster than multimodal (no audio encoder pass), and most regex misses are clean transcripts where it's the right path.
- Three-tier, dropping audio-only Tier 4. Rejected: Moonshine can crash, the VAD can fail to endpoint on degenerate input, and the orchestrator should still be able to interpret a raw WAV. Keeping Tier 4 costs nothing — it's the existing code path.
- Make Tier 3 always-on instead of an escalation step. Rejected: adds 200–500ms to every regex-miss case for a robustness gain that's only needed on degraded transcripts.

**Why this:** each tier is strictly more robust than the next, costs more, and only fires when the previous tier couldn't decide. Median utterance pays Tier 1; difficult utterances escalate naturally; system never silently fails because a higher tier always exists.

### Decision 4: Orchestrator gains `/dispatch` and `/listen/text`; `/listen` is extended additively with an optional `transcript`

```
POST /dispatch   { tool, params, transcript }    # Tier 1
POST /listen/text { transcript, source }         # Tier 2
POST /listen      WAV  + optional transcript     # Tier 3 (with) / Tier 4 (without)
```

All four endpoints share the same downstream plumbing (`execute_voice_play` / `execute_voice_post_action`) and emit the same `radiobox.span/v1` shape. The wakeword container picks the endpoint per turn; the orchestrator never has to guess which tier it's serving.

**Alternatives considered:**
- One unified `/listen` with discriminator fields. Rejected: muddles the contract, makes per-tier rate-limiting and observability harder, and complicates the satellite-side dispatch logic (build a multipart with optional fields vs. pick one of three URLs).
- Three separate endpoints, with `/listen` deprecated. Rejected: pre-production but `/listen` is the existing contract for dev-replay (`radiobox listen <wav>`) and the audio-only fallback. Extending it additively with `transcript` keeps both uses alive; the multimodal-with-hint and audio-only paths share an endpoint and differ only by whether `transcript` is present.

**Why this:** clean per-tier observability and rate-limiting, simple satellite dispatch logic, and `/listen` retains its dev-replay role.

### Decision 5: Tier 2 → Tier 3 escalation trigger depends on whether Moonshine exposes confidence

Two sub-cases, one of which we'll pick during the spike:

- **(A) Moonshine confidence available.** Satellite computes `confidence`; if below threshold, satellite jumps directly to Tier 3 (skipping Tier 2 entirely). Tier 2 is reserved for clean transcripts. Threshold tuned during the spike.
- **(B) Moonshine confidence unavailable.** Satellite always tries Tier 2 first on a regex miss. Orchestrator inspects the LLM's response: null tool call, refusal-shaped output, or low-confidence schema match → orchestrator returns a `escalate_to_tier3` typed response, and the satellite re-issues to `/listen` with the WAV + transcript. One serial round-trip on the worst path.

**Alternatives considered:**
- Always do Tier 3 on regex miss, skip Tier 2. Rejected: see Decision 3.
- Have the orchestrator decide *all* escalation, including Tier 1 → 2 (i.e. satellite always sends audio + maybe transcript, orchestrator picks). Rejected: defeats the "fast path doesn't need Ollama" property and adds LAN traffic for every regex hit.
- Have the satellite re-call orchestrator with the same audio attached even on Tier 2 in case escalation is needed. Rejected: pre-uploads bulk audio for the common case where Tier 2 succeeds.

**Why this:** if Moonshine gives us a confidence signal, we use it (cheaper, fewer round-trips); if it doesn't, we still get the robustness benefit, just with a serial escalation in the worst case. Both shapes are observable and tunable later.

### Decision 6: Regex grammar requires both verb and entity tokens, with no partial-match playback

The grammar matcher returns one of:
- `Match { tool, params }` — confident, with both a verb and (where required) an entity token present
- `VerbOnly { tool, params }` — for verb-only commands ("stop", "pause") that don't need an entity
- `NoMatch` — anything else

A `Match` requires:
- A canonical verb token (drawn from `verbs` in the manifest)
- For verbs that take an entity (e.g. `play`), at least one canonical entity token from the relevant table (e.g. station names)
- No "filler" tokens that suggest a longer/different intent (e.g. "play Radio 4 in the kitchen" should NOT match — kitchen is not a known token, so the matcher falls through)

Matches that look "partial" (verb only when entity expected; entity only without verb; multiple entities) all return `NoMatch` and fall through to Tier 2.

**Alternatives considered:**
- Fuzzy match with a confidence score (Levenshtein, etc.). Rejected: introduces a probabilistic NLU layer where we want a deterministic one. Fuzzy matching is what the LLM is for.
- Allow partial matches and degrade gracefully. Rejected: a wrong fast-path action is worse than a slow path. Fail closed.

**Why this:** the regex layer never fires on ambiguous input. Anything outside the closed set falls through to a model that can handle nuance.

### Decision 7: VAD endpointing replaces the 4000ms fixed window; max-utterance cap of 5000ms

VAD configuration:
- Trailing silence threshold: 300ms (post-wake)
- Min utterance: 200ms (filter out cough/door-slam → wake → silence)
- Max utterance: 5000ms hard cap (long enough for "play that podcast about gardening with the woman from yesterday's Today programme"; short enough that a hung mic doesn't stall forever)
- Pre-roll: keep the existing pre-roll buffer so the start of a fast-spoken command isn't clipped

**Alternatives considered:**
- silero-vad-onnx. Higher quality, ~5MB ONNX, runs at >50× real-time on Pi5.
- webrtcvad. Smaller (~100KB), pure C, but more sensitive to background noise.

We'll pick during the spike based on false-trigger rate against the ReSpeaker XVF3800's own AEC+VAD output. Either works architecturally.

**Why this:** matches the user's actual speaking cadence rather than imposing a 4-second wait on every utterance, while bounding the worst case so a stuck mic doesn't break the loop.

### Decision 8: Audio-only Tier 4 is the strict-crash fallback only — not a routine path

Tier 4 fires only if Moonshine is unavailable (process crashed, ONNX session failed, model file missing) or VAD never endpoints within the max-utterance cap. It is *not* the "Moonshine is uncertain" path — that's Tier 3.

The wakeword service tracks Moonshine's runtime health (last successful inference timestamp, recent error rate). If Moonshine is unhealthy, all turns route to Tier 4 until health is restored, with a single warning log per transition.

**Why this:** keeps the surface where Moonshine is a hard dependency for "good" behaviour, but never a single point of failure for "any behaviour at all." Wake → speak → play still works in degraded mode.

## Risks / Trade-offs

- **[Risk] Moonshine Tiny accuracy on far-field UK English with the ReSpeaker XVF3800 is unmeasured.** → Mitigation: spike with a 50-utterance corpus before building the orchestrator endpoints (item 1 in proposal's spike list). If WER on closed-set tokens exceeds ~5%, this whole change does not deliver its main benefit; reconsider before continuing.
- **[Risk] Moonshine Tiny ONNX may not expose per-utterance confidence.** → Mitigation: Decision 5 has a fallback shape that works regardless. Resolved by item 2 in the spike list.
- **[Risk] Gemma may behave oddly when given both audio and a transcript hint** (e.g. echo the transcript instead of generating a tool call, or trust the transcript over the audio when the transcript is wrong). → Mitigation: item 3 in the spike list. The audio+transcript path can be made conditional or the prompt template tuned to "the user said the following — use the audio for ground truth and the text as a tie-breaker."
- **[Risk] Wakeword container image grows ~100MB.** Pi5 16GB has the headroom, but cold-pull on first deploy is slower. → Mitigation: image growth is a one-time cost; routine deploys hit cached layers. Acceptable.
- **[Risk] Regex grammar drift between Rust and Python.** → Mitigation: Decision 2's CI assertion. The manifest is committed; PRs that change `radiobox-common` station tables and forget to regenerate the manifest fail CI.
- **[Risk] VAD false-endpoints on a short pause mid-utterance** ("play... Radio 4" with a 400ms pause). → Mitigation: 300ms trailing-silence threshold is on the longer side of typical interjection pauses; tune up if observed in real use. Test corpus includes mid-utterance pauses.
- **[Risk] Tier 3 escalation adds an extra LAN round-trip in the no-confidence-signal sub-case.** → Mitigation: only fires on regex miss + LLM null/refusal, which should be rare in practice. Observable via `rank_path` distribution.
- **[Risk] Routing-decision split between satellite (Tier 1↔2 / Tier 4) and orchestrator (Tier 2↔3) makes the flow harder to reason about.** → Mitigation: every tier transition is logged with its trigger; the four `rank_path` values let us reconstruct the chain from spans alone.
- **[Trade-off] Two NLU paths (regex grammar + LLM tool call) where today there's one.** Acceptable: the regex grammar is small, deterministic, generated from the Rust source, and CI-checked. The maintenance cost is bounded; the latency win is large.
- **[Trade-off] Audio-only Tier 4 path is now vestigial in the steady state — it exists for crash safety but rarely fires.** This is fine: keeping working code paths around for crash safety is cheap.
- **[Trade-off] Eval-corpus turns get larger** because each fixture should now run through Tier 1, Tier 2, and Tier 3 to assert behaviour. CI time grows. → Mitigation: only run the full matrix on the `voice_eval` job; PR CI runs a smaller subset.
