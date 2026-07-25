# Proposal: bump ASR model from small.en to medium.en

## Why

The 2026-07-24 voice-failure audit (`.scratch/voice-reliability/`, F-numbers
refer to `.scratch/archive/voice-turn-failures-2026-07-24/`) found the
production `whisper.cpp/ggml-small.en` model garbling command words on
several real household turns:

- "Jarvis, resume" → `my job is resume.` (F2 — unknown_entity error)
- "Jarvis, resume playing" → `my job is resume playing.` (F3 — answered by
  the now-playing skill instead)
- "Jarvis, increase volume" → `great jarvis, increased volume.` (F7 —
  misrouted to the bbc skill)

Ground-truth large-v3 transcription of the same audio gets every one of
these right — the information is in the audio; small.en is throwing it
away, and everything downstream (strip, picker, Gemma) inherits the
garbage.

small.en also has its own latency failure: on the 2026-07-24 30-clip
household corpus it timed out on 3/30 real clips at the 1500 ms orchestrator
ceiling — including the exact clip behind F7. So the swap fixes both an
accuracy defect and a latency-tail defect at once.

## Decision

Triage 2026-07-24, re-measured on the Mac Studio 2026-07-25:

| model | warm p50 | warm p95 | timeouts @1500ms |
|---|---|---|---|
| small.en (prior prod) | 311 ms | 429 ms | **3/30** (incl. F7's clip) |
| medium.en | 574 ms | 666 ms | 0/30 |
| distil-large-v3 | — | — | server never came up |

**Decision: option 1, straight upgrade to `ggml-medium.en`.** A
low-confidence second-pass architecture (re-transcribe with a bigger model
only when avg logprob / no-speech prob is poor) was considered and rejected
as unnecessary — medium.en's warm p50/p95 leave ample headroom under the
1500 ms client timeout (and comfortably beneath the 1300/1500 ms rollback
gate), so there's no latency budget to protect by keeping small.en on the
fast path. The added complexity of a second pass (confidence scoring,
double-decode plumbing, two more failure modes) isn't justified when the
straight swap already fits inside budget.

`distil-large-v3` is disqualified: it won't load in the deployed whisper-rs
binary — the process hangs at model load and the port never binds. Loading
it would require a whisper.cpp version bump, which is out of scope for this
change.

## Acceptance re-check (per-clip, 2026-07-25 gate run)

The source issue's acceptance asked for the four audit transcripts to "come
out clean". Honest per-clip result against the wake-clip corpus (note: clips
are the truncated ~1.2 s preroll + first window, so neither ground truth nor
replay covers the full utterance):

| clip (turn) | small.en | medium.en |
|---|---|---|
| F2/F1-cluster `a647afb8` "Jarvis, resume" | `my job is resume.` | `play jarvis resume.` |
| F3 `8371d0e1` "Jarvis, resume playing" | `my job is resume playing.` | `the day job is resume playing.` |
| F7 `0b15e7a1` "Jarvis, increase volume" | **timeout @1500 ms** | `your job is increase volume.` |
| F4 `4daae538` "forward … 25 minutes" | n/a — clip holds only the wake phrase ("Thank you, Jarvis"); the command speech is not in the corpus and cannot be replayed | n/a |

So: medium.en recovers the **command words** on every replayable failure
clip ("resume", "resume playing", "increase volume") and removes the F7
timeout, but the **wake-prefix garble persists** ("the day job is…", "your
job is…") — the transcripts are *not* fully clean, and the misroute defect
is still carried by issue 03's fuzzy wake-prefix strip (see Sibling
coupling). This is the on-the-record residual risk of shipping this change
before 03: F2/F3-shaped misroutes remain possible until 03 lands; what this
change fixes outright is the timeout defect and the loss of command words.

## Follow-up clarify decider coupling (fixed in this change)

The final `make test-all` gate before deploy exposed a second, narrower
coupling beyond the wake-prefix residue above: `deploy/satellite/tests/follow-up-clarify-e2e.sh`
class 3 (vague request → clarification window → reply "BBC Radio 4" →
should resolve and play) FAILED with the dev ASR on medium.en and PASSED on
base.en (A/B verified twice, 2026-07-24). Mechanism: medium.en transcribes
the fixture reply as `bbc radio 4` (lowercase, no trailing period) —
differently shaped than base.en's transcript — and
`crate::follow_up::GemmaDecider.decide` (temp-0 Gemma) classified the
lowercase, unpunctuated form as `unrelated` instead of `command`, so the
follow-up window discarded a valid reply and nothing played. The transcript
reaching the decider was clean; this was prompt/casing sensitivity in the
LLM classification step, not an ASR defect, but it would have shipped
silently with this model bump.

Fix (`crates/radiobox-orchestrator/src/follow_up.rs`,
`resolve_decision`): before consulting the Gemma decider for an OPEN
prompt's reply (no closed candidate set — e.g. "what would you like to
play?"), check whether the reply is a closed-vocab live-station phrase the
BBC skill's regex claim machinery (`BbcSkill::claims_live_station`, the
same `normalise_utterance`-backed regex used on a normal wake turn) would
recognise. If so, classify it `Command` deterministically without invoking
Gemma at all — canonical station replies become immune to ASR model shape
instead of relying on the LLM decider being robust to casing/punctuation.
Closed-prompt replies and anything the regex doesn't recognise are
unaffected and still go through the decider exactly as before.

This does not change any `continued-conversation` spec requirement — the
spec describes the "confident complete command" *outcome* (class 2/3
resolves and runs), not the mechanism that decides it; making that
mechanism more robust is a pure reliability fix at the same behavioural
contract.

## Sibling coupling

medium.en still fuzzes the wake word on roughly half of the household clips
("your job is…" instead of "hey jarvis…") — it fixes the *command* words,
not the wake prefix. That residue is handled by
`.scratch/voice-reliability/03-fuzzy-wake-prefix-strip.md`. medium.en and
issue 03 together cover the misroute cluster (F2/F3/F7-shaped failures);
neither alone does — 03's fuzzy strip has nothing reliable to strip if the
command words themselves are wrong, and medium.en alone still routes on a
garbled wake prefix.

## What Changes

- The Mac Studio ASR server SHALL load `ggml-medium.en.bin` (1.5 GiB) instead
  of `ggml-small.en.bin` (465 MiB) as the default model.
- The deployed `RADIOBOX_ASR_MODEL_ID` SHALL become
  `whisper.cpp/ggml-medium.en`.
- The `asr-server` capability's **Transcription latency budget** requirement
  SHALL be re-baselined around the 2026-07-25 medium.en measurements below.
  `RADIOBOX_ASR_TIMEOUT_MS` stays at 1500 ms — untouched, as before.
- The deploy playbook's pinned model URL/sha256 (in
  `deploy/ansible/inventory/group_vars/mac_studios.yml`) SHALL move to
  `ggml-medium.en.bin`, same idempotent download-and-checksum shape as the
  small.en swap.
- `make asr-server-dev` (laptop dev ASR) SHALL default to
  `ggml-medium.en.bin` so dev and prod don't drift.

## Capabilities

### Modified Capabilities

- `asr-server`: change the deployed model from `ggml-small.en` to
  `ggml-medium.en`, update the model-id string, and re-baseline the warm
  latency bound against the 2026-07-25 M1 Max measurements.

## Impact

- **Code**: `crates/radiobox-asr-server` — the GGML loader takes any model
  via `RADIOBOX_ASR_MODEL_PATH`; no production-path Rust changes.
- **Deploy**: `deploy/ansible/inventory/group_vars/mac_studios.yml` — four
  variables move together (`radiobox_asr_model_id`,
  `radiobox_asr_model_filename`, `radiobox_asr_model_url`,
  `radiobox_asr_model_sha256`); no role logic changes. `Makefile`'s
  `asr-server-dev` target's default model path also moves.
- **Vocabulary**: `deploy/asr-vocabulary.txt` stays unchanged.
- **Latency**: warm p50 rises from 311 ms (small.en) to 574 ms (medium.en);
  warm p95 rises from 429 ms to 666 ms. Both stay well under the 1500 ms
  client timeout and under the 1300/1500 ms rollback gate. Timeouts drop
  from 3/30 to 0/30 on the household corpus — a net latency-tail
  improvement despite the higher median.
- **Disk/RAM**: model file goes 465 MiB → ~1.5 GiB. Prior small.en file
  stays on disk for one-revert rollback, as with the base.en → small.en
  swap. Disk headroom on the Studio checked 2026-07-25: 276 GiB free — a
  third resident model is a non-issue.
- **Download**: `install_model.yml`'s `get_url` timeout is raised 300 s →
  900 s in this change — 300 s would need ≥5.1 MB/s sustained for the
  1.5 GiB file, which is plausible but was never asserted; 900 s gives 3×
  slack.
- **Cold start**: the spec's 240 s cold-compile bound and the deploy's
  300 s `wait_for` are **carried forward from small.en, not re-measured for
  medium.en** — the truly-cold path (no Metal kernel cache) only occurs on
  a fresh machine/OS update and is hard to reproduce in advance. The port
  binds before the lazy first-RPC compile, so `wait_for` is unlikely to be
  the failing edge; the first production deploy (task 4.1) is the first
  real test. If it does time out: the Studio is left with the old daemon
  booted out — rollback is the documented one-commit revert of the four
  group_vars + `make deploy-macstudio`, which reinstates small.en from the
  file already on disk (no re-download).
- **Hardware**: Mac Studio M1 Max (`MazdasMacStudio`) only. No Pi or VM
  impact.
- **Risk**: medium.en still fuzzes the wake prefix on ~half of clips — not
  fixed by this change alone (see Sibling coupling above). Accepted; tracked
  by issue 03.
