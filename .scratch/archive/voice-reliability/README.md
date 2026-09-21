# Voice reliability programme — from the 2026-07-24 failure audit

Source: `.scratch/archive/voice-turn-failures-2026-07-24/README.md` (the
day-long audit: 24 real commands, 10 failures, whisper-large ground truth vs
prod pipeline, all turn_ids replayable in Loki). F-numbers below refer to
that document.

Strategic frame (decided 2026-07-24): **no architecture pivot.** The failures
concentrate in the front of the pipeline (VAD, small.en ASR) and in a
cross-cutting design stance — every stage acts with full confidence on dirty
input. The structure (satellite/orchestrator/resolver, spans, clip corpus) is
sound and is what made the audit possible. Path: targeted fixes under one
design rule, plus automated measurement.

Design rule to apply across issues: **every stage must be able to say
"unsure", and unsure degrades to clarification/echo-back — never to a
state-changing action.**

Pivot tripwire: if the nightly turn-success rate (issue 06) plateaus below
~90% after issues 01–05 land, revisit the architecture question with that
data.

Triage 2026-07-24/25: **all six are ready-for-agent** (04 = announce+undo,
not echo-confirm; 06 = runs on the Mac Studio, metrics via Loki→Grafana).
01 was benchmarked on the Studio 2026-07-25: straight upgrade to
**ggml-medium.en** (p50 574ms / 0 timeouts vs small.en's 3/30;
distil-large-v3 won't load in the deployed binary) — details in the issue.

Implementation 2026-07-25 (scratch loop): **all six landed** — 01 cdb51ec,
02 d44fd4c, 03 0223249, 04 1639e27, 05 77f7313+14ece17, 06 6a621dc. Each is
an OpenSpec change (bump-asr-to-medium-en, vad-short-command-endpointing,
fuzzy-wake-prefix-strip, salvaged-state-change-announce-undo,
spotify-bare-play-resume + spotify-search-fallback-ladder,
nightly-turn-audit) pending apply/archive. Known residuals: F9's clip
(4acf1229) provably unfixable by VAD threshold rules (see 02); wake-prefix
garble residue is covered by 03 only after the medium.en deploy; the pivot
tripwire (<90% plateau) is now measurable via 06's nightly metric.

Issues, in expected-yield order:

1. `01-asr-low-confidence-second-pass.md` — small.en garbles wake word into
   content; large-v3 hears everything (would kill F2/F3/F7, starves F4/F5)
2. `02-vad-short-command-endpointing.md` — VAD no-speech bail eats short
   commands (F1, F8, F9 — incl. the unstoppable timer chime)
3. `03-fuzzy-wake-prefix-strip.md` — "my job is…"/"great jarvis…" survive
   the strip and poison routing (F2, F3, F7)
4. `04-state-change-confirmation-gate.md` — salvaged `start_timer` from a
   seek utterance armed a real timer at 0.9997 picker confidence (F4, F5)
5. `05-spotify-entity-and-bare-play.md` — `unknown_entity` on resolvable
   track, `validation` error on bare "play spotify" (F6, F10)
6. `06-nightly-turn-audit.md` — automate the manual audit into a daily
   turn-success metric + failure taxonomy

Related: `.scratch/wake-false-activation-reduction/` (clip corpus eval),
`.scratch/corpus-replay-per-quant-ci-gating/` (replay gating),
`.scratch/voice-turn-mixup/` (69522a4 fixed the *follow-up* wake-prefix
variant of issue 03).
