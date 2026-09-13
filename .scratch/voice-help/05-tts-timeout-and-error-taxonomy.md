# Long help answers vs TTS timeout + misleading tts_unreachable on timeout

Status: item 2 done (implemented 2026-08-02, see Comments); item 1 out of scope
by the 2026-08-01 decision. Issue stays open only as the record for item 1's
"revisit if it actually fires" condition.
Reported: 2026-07-27
Reporter: agent (found verifying voice-help on the Pi)

Two follow-ups from the 2026-07-27 voice-help verification:

1. **Piper `/speak` blocks until playback completes**, so spoken-answer
   length is bounded by `RADIOBOX_TTS_TIMEOUT_SECS`. The timers-basics help
   answer took 10.45 s against the 10 s default → the turn routed and
   composed correctly but the answer was never spoken. Mitigated by
   `tts_timeout_secs: "30"` in `group_vars/pi.yml`; consider whether the
   authored-doc shape test should also enforce a max spoken-length budget
   per answer (words ≈ seconds proxy) so authored content can't outgrow
   the timeout silently.

2. **A reqwest timeout maps to `TtsError::Unreachable` / kind
   `tts_unreachable`** (`crates/radiobox-orchestrator/src/tts.rs`) — a
   10-second-slow success reads as "service unreachable", which misled
   diagnosis (health said reachable, speak said unreachable). Split
   timeout from connect-failure in the error taxonomy.

## Decision (mazda, 2026-08-01)

**Item 2 only: split timeout from connect-failure in the TTS error taxonomy**
(`crates/radiobox-orchestrator/src/tts.rs`). Mechanical, no judgement calls.

**Item 1's CI length-gate is NOT in scope.** The `tts_timeout_secs: "30"`
already in `group_vars/pi.yml` leaves ~3x headroom over the longest authored
answer, and a words≈seconds proxy is crude enough (Piper's rate varies with
voice and content) that it would either need a large fudge factor or produce
false failures — while capping how thorough a help answer may be, which is a
constraint on the content rather than the code. Note the two items compose:
once the taxonomy is right, a future overrun logs as `tts_timeout` instead of
the misleading `tts_unreachable`, so the next occurrence is self-diagnosing
rather than silent. Revisit the gate only if that actually fires.

Related: picker-classifier misroute of help questions (fixed 2026-07-27:
help rows in `sounds/picker_aug.csv` → class `llm_fallthrough`, regression
test `committed_weights_route_help_questions_to_the_aggregator`); the
routing layer needs its own CI gate — cross-file with
`.scratch/corpus-replay-per-quant-ci-gating`.

## Comments

**2026-08-02 (scratch-loop):** Item 2 implemented in
`crates/radiobox-orchestrator/src/tts.rs` (only file changed). New
`TtsError::Timeout { base_url, timeout_secs }` → kind `tts_timeout`, message
"TTS request to {base_url} timed out after {timeout_secs}s" (deliberately
contains no "unreachable" substring, so a Loki grep separates the two).

Scope went **wider than the two `.send()` call sites**, on a critic finding that
was proved by execution rather than argued: reqwest applies its client-level
timeout "from when the request starts connecting until the response body has
finished", so the three `.json()` body reads can also fail with
`is_timeout()` — and they were mapping everything to kind `internal`. A stall
that begins *after* response headers are already flowing would therefore have
logged as a third, unremarked kind, defeating the whole point of the split. All
five transport-error sites now route through one `TtsClient::timeout_if`
helper; every non-timeout message is preserved byte-identically.

Deliberately unchanged (they are not timeouts): the `!self.enabled` early
returns in `health`/`speak_with_warmup`, the non-success-status branch in
`health`, and `map_error`.

TDD: red → green twice. Round 1 (qwen-implementer, 2 rounds): 2 of 3 new tests
failed `left: "tts_unreachable", right: "tts_timeout"`. Round 2 (supervisor,
after the critic): both body-stall tests failed `left: "internal", right:
"tts_timeout"`. Tests drive a **real reqwest client against a real socket** —
wiremock `set_delay` for the send-side timeout, a bind-then-drop port for the
connect failure, and a raw `TcpListener` that flushes headers promising a
64-byte body then stalls forever for the body-read timeout (wiremock cannot
produce that shape; it delays headers and body together). The critic separately
verified the feature is not decorative by reverting the `is_timeout()` branch
and watching the test fail, then restoring the file byte-identical.

Tests: 6/6 in `tts::tests`; `make test-local` exit 0.

### Critic findings dismissed on the record

- **No OpenSpec spec delta for the new `tts_timeout` kind.**
  `openspec/specs/spoken-response/spec.md:18-23` documents `tts_unreachable`
  for the "service is not reachable" WHEN, and that scenario remains true and
  uncontradicted — the change is purely additive. Nothing branches on
  `TtsError::kind()`; `speak_error`/`speak_for_voice` in `confirmation.rs`
  ignore it, so the value is diagnostic-envelope-only and no spoken or control
  behaviour changed. Standing up a whole `openspec/changes/<name>/` dir for one
  additive scenario was judged disproportionate to a loop iteration. **Flagged
  for human review** — the counter-argument (the spec is the only place the
  public error-kind contract is written down, and it now omits a branch an
  API consumer of `/listen`/`/say` can observe) is legitimate. Fold the
  scenario in whenever `spoken-response` is next deltaed.
- **`cfg_for` test helper duplicates every `Config` field.** Real, but not
  this change's fault: it is now the 4th such hand-written literal alongside
  `confirmation.rs:216`, `conversation.rs:746`, `whatsapp_inbound.rs:334`.
  `Config` has no `Default` and the crate has no shared test-config builder.
  Followed existing precedent rather than deviating; raised separately as
  `.scratch/config-test-builder/`.

Verified clean by the critic, no action needed: nothing in `satellite/`,
`resolver/`, `deploy/` Ansible verify probes, or the NAS Grafana/Loki alert
rules string-matches `tts_unreachable` or enumerates TTS kinds, so there is no
version-skew or rollback hazard from a new kind appearing in the envelope.

**Unblocks** `.scratch/archive/vm-piper-speak-hang/` — its triage decision named this
change as the prerequisite. Caveat for whoever picks that up: this diff makes
the *pre-headers* stall (the literal symptom recorded there: "accepts the TCP
connection then never responds") log as `tts_timeout`, and now the post-headers
stall too. Prod runs `tts_timeout_secs: "30"`, so a stall must exceed 30 s to
surface at all.
