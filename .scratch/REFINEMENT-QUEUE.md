# Refinement queue — what to refine next to reach `ready-for-agent`

Written 2026-11-11 from a read of every open `.scratch` issue. The `ready-for-agent` queue is
empty; this is the ordered list of issues to refine to fill it. The `Status:` line in each
issue still wins. Nothing here has been relabelled.

Ranking = household impact × how often it bites × how little is missing. "Missing" is the
one thing that stops an agent picking it up: a decision from Maz, or a piece of evidence an
agent can fetch first.

## A. One decision away (refine these first)

| # | Issue | Why it ranks here | What is missing |
|---|---|---|---|
| 1 | ~~`pi-wifi-dropoff-and-silence-alert`~~ **REFINED 2026-11-11 → ready-for-agent** | Five provisioned Grafana rule files alert nobody. Every silent outage so far (4 h Wi-Fi, 13 h Ollama, 4 d WhatsApp, 18 d span export) was found by talking to the box. | Decided: self-hosted ntfy on the NAS, LAN-only, Android + WireGuard. Ollama companion rule dropped (`ranker-probe-degraded` covers it). Spec in the issue's "Refined 2026-11-11". |
| 2 | **`01` REFINED 2026-11-11 → ready-for-agent (option C, 800 ms + clip tail)**; **`02` REFINED 2026-11-11 → ready-for-agent (ellipsis → continuation window, boop; tail later from 01 data)** |  Largest counted failure class in the list: 33 `vad-bail` turns in ~5 weeks. Long lead time: the fix needs ~2 weeks of new clips after a Pi deploy, so it should ride the next release. | Approve "the clip spool keeps recording ≥1.5 s past the window-1 end (bail or endpoint), clip only, turn latency unchanged". That is a loop-able satellite change. Separately for `02`: yes/no on using whisper's trailing `...` to open a follow-up window instead of routing a truncated command. |
| 3 | **`whatsapp-bridge-stability/06` REFINED 2026-11-11 → ready-for-agent (A+B+C, 3 serial units)** | 4-day silent outage, second 405 this year, expected every few months. Layers A–C are already specified with tests and files. | Confirm scope (A self-heal + B honest error; C detection folds into #1 if alerts get a channel), the spoken wording, and that the bridge may fetch web.whatsapp.com at startup (fail-open). Split into two or three loop units. |
| 4 | **`deferred-ack-then-silence/01` REFINED 2026-11-11 → ready-for-agent (satellite retracts ack + shopping-list pre-claim)** | The box says "will do" and then does nothing, silently. | Pick for (a): "an ack already played ⇒ a no-route must speak" (via `/cancel-ack` returning `already_fired`) or "drop the 0.80 gate for verifier-scored wakes". Recommend the first; it is an invariant, not a threshold. Approve (b): a shopping-list pre-claim for "put/add X on/to the shopping list". |
| 5 | **`bbc-resume-after-pause/04` REFINED 2026-11-11 → ready-for-agent (loop + rate guard, boop, park confidence)** | A 1.3 s capture became a 15-word invented transcript and replaced a BBC programme with Spotify. | Decide the guard: repeated n-gram loop and/or words-per-second ceiling against `vad_speech_ms`, placed beside the `non_speech` guard. Recommend both (deterministic, unit-testable). Park the "higher confidence to replace playing content" question. Listening to the clip is optional context, not a blocker. |
| 6 | **`search-improvements/17` REFINED 2026-11-11 → ready-for-agent (query-coverage ≥ 0.5 on legacy auto-play; priority low)** | A nonsense name still plays a real podcast on one shared token. The VM gate no longer reds only because the test's probe name was changed (`03f15b85`); the matcher looks unchanged — confirm. | Approve the rule: tier1 catalogue/RSS matches need a query-coverage floor, set to the tightest value that leaves the search corpus unchanged. The TDD sketch is already in the issue. Re-rate priority (no longer blocks the gate). |
| 7 | **`tts-image-unbuildable/01` REFINED 2026-11-11 → ready-for-agent (guard test + untrack egg-info)** | Main defect fixed (`ec2de5e8`: lock un-ignored, rustup toolchain, `--locked`). Two residuals remain and both are mechanical. | Nothing to decide. Trim the issue to: (i) guard test that no `.dockerignore` excludes a committed `Cargo.lock` (none found under `scripts/tests` or `deploy/_lib/tests`); (ii) untrack `satellite/src/radiobox_wakeword.egg-info/` (6 files still tracked though `.gitignore` lists `*.egg-info/`) — this is the `-dirty` wakeword image landmine. Then relabel. |

## B. One evidence step away (an agent can fetch it, then a decision)

| # | Issue | Evidence step | Decision after |
|---|---|---|---|
| 8 | **`bbc-resume-after-pause/03` REFINED 2026-11-11 → ready-for-agent (open-prompt reply = answer; narrowed never-silent)** | Code-read diagnosis of why the orchestrator held `pending_kind=repeat_that` when the satellite armed `clarification`, with a failing test. | Confirm the invariants: a clarification question arms a clarification pending kind; a failed `run_command` inside a follow-up window always speaks. |
| 9 | **`bbc-resume-after-pause/05` REFINED 2026-11-11 → ready-for-agent (fenced ≤5-word resume shortcut)** | All three sightings were on medium.en. Replay the three NAS clips through prod ASR (large-v3 + prompt, since 2026-11-01). | Fixed by ASR → shrink to classifier corpus rows for the weather sink. Still misheard → approve the `resum(e\|ed\|ing)` pre-claim and its "paused/stopped within N minutes" bound. |
| 10 | **`voice-turn-mixup/04` REFINED 2026-11-11 → ready-for-agent (retitled; evidence pull only)** | Already reframed: ~90 % of the delay is mpv open → first audio, not MediaSelector. Pull the `resolver.mpv.first_playing` distribution from the span archive, split by `selectionunavailable` vs normal. | Retitle, then pick a mitigation from the numbers. |
| 11 | **`search-improvements/11` REFINED 2026-11-11 → ready-for-agent (C: probe sees programmes index; empty-feed tier1 → tier3)** | Re-repro on the VM (`POST /listen` text, a few runs, read `voice.intent` kind). Extraction changed twice since filing. | Close as fixed, or pick the layer. |
| 12 | **`kev-decision-model/01` REFINED 2026-11-11 → ready-for-agent (prod-Studio measurement + fixed go/no-go bar)** — **MEASURED 2026-11-11: GO Kev-4B ranker-only (p95 52 ms, no Gemma slowdown, no swap); next = integration refinement** — ranker 95 % vs 70 % | Unblocked: the M5 Ultra arrived 2026-10-28. Re-run `spike/run_spike.py` against a Kev server on the Ultra for prod-hardware latency. | Ranker-only integration (the recorded recommendation). Highest quality gain on this list once measured. |
| 13 | **`corpus-replay-per-quant-ci-gating` + `improving-evals/01` REFINED 2026-11-11 → ready-for-agent (test-all leg + nightly ntfy; drop Vally, Option B)** | The parked runner question has changed shape: `test-all` now runs on the Studio, next to prod Ollama. Check what a corpus-replay + routing-matrix leg costs in wall time there. | Decide: an LLM-drift leg in `test-all` on the Studio, yes/no, and which harnesses. `improving-evals` then narrows to the stale-harness clean-up list it already contains. |

## C. Gate reliability (cheap, protects the loop itself)

A false red made the 2026-11-10 loop revert two finished items, so these are worth more than
their "low" labels suggest.

| # | Issue | What is missing |
|---|---|---|
| 14 | **`vm-test-suite-gaps/04` REFINED 2026-11-11 → ready-for-agent (A + B: mute kitchen_mic for e2e + named cause)** — live false wake supersedes an e2e turn | Pick: mute VM capture during e2e legs, name the cause on `skipped_superseded`, or both (recommend both; the named cause is a few lines). |
| 15 | **`vm-test-suite-gaps/02` REFINED 2026-11-11 → ready-for-agent (hardening + VM-only self-heal)** — env left in fixture mode | The root cause is unknown, but "How to proceed" step 2 (site-specific bak names, refuse to snapshot a fixture-mode env, loud verify failure) needs no root cause. Approve shipping the hardening without it. |
| 16 | **`vm-test-suite-gaps/03` REFINED 2026-11-11 → ready-for-agent (stall pre-probe + diagnostics + VM-only self-heal)** — PipeWire engine wedge | Same shape: fix candidate (a), a pre-probe that names "engine stall", needs no recurrence. Approve. |
| 17 | **`dev-vm-tmp-perms-regress-on-boot/01` REFINED 2026-11-11 → ready-for-agent (remote tmp off /tmp + VM self-heal + auditd catch)** | Three occurrences, culprit unknown. Decide: ship a workaround (e.g. Ansible `remote_tmp` out of `/tmp`) or keep waiting for an audit-rule catch. |

## D. Needs a design session before it can be sliced

| # | Issue | Note |
|---|---|---|
| 18 | **`architecture-debt-survey/07` REFINED 2026-11-11 → ready-for-agent (archive step 2 only; unit A after rewind+resume archived)** | Step-2 soak ended ~2026-10-07. Owed: archive `resolver-playback-pause-and-respawn-fixes` (2 unticked tasks), then finalise the "Refactor unit A — Spawn" draft. Its pins need re-deriving: `live-rewind-lands-on-target` and `live-resume-where-paused` changed the same resolver code since. |
| 19 | **`wake-corpus-workflows/03` REFINED 2026-11-11 → ready-for-agent (A: train/export + per-speaker compare + sync; agent stages later)** | Status is stale: its blocker (the verifier shipping) cleared 2026-10-02. The pipeline now matters for the family-voice retrain (verifier loses ~10 % of higher voices). Update for `.npz` weights and the numpy scorer, then slice the script stages. |
| 20 | **`gemini-web-query-skill` REFINED 2026-11-11 → ready-for-agent (unit 1 = OpenSpec proposal for review; German ASR filed as `asr-german-questions/01`)** | Family request from May. Constraints are stale (32 GB Studio, pre-Ultra). Needs a grilling session: cloud vs local, privacy, routing surface. |
| 21 | **`timer-improvements` REFINED 2026-11-11: 02 → ready-for-agent (Studio TTS bake-off); 04 → ready-for-agent (queue, stop-one, duration announce for coexisting timers; live bug); 05 after 04** | `02` was parked behind the Ultra, which is here. Engine choice first; `04`/`05` follow. |
| 22 | `live-resume-where-paused/01` — **skipped 2026-11-11: waits for Maz's live check 3.4 + archive** | Low priority, facts already gathered. Refine after the open change's live check (task 3.4) and archive, so the spec delta does not collide. |
| 23 | **`wake-to-confirmation-latency-observability` REFINED 2026-11-11 → ready-for-agent (derive path from spans + nightly per-path metrics + 2× p95 ntfy rule)** | Premise stale since the 2-path wake loop; check whether later latency work already covers it before redesigning. |
| 24 | **`decision-ladder` NEW 2026-11-11 → ready-for-human (Maz's design decisions D1–D6)** | Maz's idea: a ladder of regex → picker → Kev → larger LLM → Gemini (web), with spoken cues. The write-up recommends two ladders (routing and work), a `PassUp` signal plus spans on every step, Gemini as a skill that routing picks rather than the last step, and a measured 27B bake-off before adding that step. The Kev ranker integration goes first. |

## Not refinable now

- Waiting on a recurrence: `spotify-refresh-token-revoked/01`, `orchestrator-llm-picks-no-tool`
  (case B), `whatsapp-bridge-stability/01` + `02`, `spotify-cold-first-play-latency`.
- Physical / in the room: `volume-set-perceptual-feel/01` + `02`,
  `family-voice-recognition-gap/01` section B (recording sessions).
- Needs Pi data first: `seek-relative-corpus` (filtered activations).
- Deferred by decision: `bbc-live-stall-recovery/02`, `conversation-state-object/03`, `voice-help/03`.
- Live proofs owed (~20 `ready-for-human` / "code landed" items): human checks, not refinement.

## Tidy-up found on the way — DONE 2026-11-11

- `whisper-medium-en-compute-regression`: **rescoped** to "can the shared 3000 ms ASR timeout
  come down on large-v3" (needs-triage). The medium.en diagnosis is dropped.
- **Archived** to `.scratch/archive/`, with inbound links repointed:
  - `bbc-resume-after-pause/01` and `02`;
  - `bbc-search-endpoint-missing/`;
  - `live-rewind-position-loss/` (its OpenSpec change `live-rewind-lands-on-target` is still
    open, and its links now point at the archive);
  - `wake-false-activation-reduction/04`. The experiment code in `verifier-exp1/` stays in
    place because `wake-corpus-workflows/03` ports it.
- New issue filed during refinement: `asr-german-questions/01` (needs-triage).
