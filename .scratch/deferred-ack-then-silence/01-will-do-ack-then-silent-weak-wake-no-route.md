# "Will do" ack, then silence: a weak-wake no-route drops the command after the satellite has already promised it

Status: code landed 2026-11-11, Pi deploy + live check outstanding (units 1 and 2 landed) — was: ready-for-agent (unit 1 landed 2026-11-11; remaining: unit 2 shopping-list pre-claim) — was: ready-for-agent (refined 2026-11-11, Maz — **(a) option 1: the satellite retracts its own ack; (b) shopping-list pre-claim, in this issue**; two serial units, see "## Refined 2026-11-11" at the bottom) — was: needs-triage
Priority: medium (user-facing broken promise. The user is told "will do", nothing happens, and nothing tells them so.)
Reported: 2026-10-19
Reporter: Claude (post-deploy check for wake-warmup-boop-race/02. Live turn by Maz.)

## What happened

Turn `08363f7e-0e55-4af3-b7be-53735e19dff4` on 2026-10-18 (Pi, UTC). It was a
re-wake 5 s after turn `36a6fb51`, whose command had been truncated (see
`.scratch/satellite-post-wake-endpointing/02`).

```
17:37:40.249 wake   wake detected confidence=0.794 (verifier_score 0.8316, passes the 0.62 enforce gate)
17:37:42.006 wake   wake.dispatch → /listen   (capture 1725 ms, vad_speech_ms 1024)
17:37:42.923 orch   raw_transcript="i always put bread on the shopping list."   stripped=false
17:37:42.925 orch   picker: classifier confident shopping-list 0.994
17:37:43.505 wake   ack.fired_deferred path=will_do.wav          <- RADIOBOX_ACK_GRACE_MS=1500 after dispatch
17:37:43.775 orch   voice.intent ok:false (scoped shopping-list, gemma4:e4b-nvfp4, 849 ms) = no tool picked
17:37:43.775 orch   orch.recv outcome=no_speech no_route_response=silent
```

The user heard "will do". Bread was not added, and nothing was said.

## Why: two independent defects

**(a) The ack and the silence contradict each other.**
- The no-route branch stays silent when `wake_confidence < RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE`
  (default 0.80; `suppress_wakeword_no_toolcall_error`,
  `crates/radiobox-orchestrator/src/http/listen/mod.rs:873`). The wake was 0.7936.
- That gate exists so accidental wakes stay quiet. By the time the no-route
  outcome is known, though, the satellite's deferred ack fired 270 ms earlier,
  so silence is no longer discretion; it's a broken promise.
- The 0.80 gate predates the wake verifier (enforcing at 0.62 since
  2026-10-02). This wake scored 0.83 there, so the verifier had already
  judged it real.

**(b) The scoped shopping-list intent picked no tool for a plain "put bread on the shopping list".**
- ASR heard "hey jarvis" as "i always", so the wake phrase wasn't stripped.
  The sentence then reads like a statement ("I always put bread on the
  shopping list") rather than a command.
- Turn 1 (`36a6fb51`) also no-routed on the same skill, from a truncated
  "put eggs on the...". Both picked shopping-list, so routing was fine. The
  extraction failed.

## Fix candidates

For (a):
- On no-route, speak the teaching backstop (or a short "sorry, I didn't
  catch that") whenever an ack already played for this turn. The orchestrator
  could learn that from `/cancel-ack`, which it already POSTs and which could
  return `{already_fired: bool}`.
- Or retire the 0.80 wake-confidence gate for verifier-scored wakes, since
  the verifier is the better false-wake filter.

For (b): add a deterministic shopping-list pre-claim for "put/add X on/to the
shopping list" (the regex pre-claim pattern already used for BBC; see memory
`asr-model-bump-llm-decider-coupling`). That frees extraction from the leading
noise.

## Evidence

- Wake clips on the NAS: `20261018T173741Z_08363f7e-0e55-4af3-b7be-53735e19dff4_c0.7936.wav` and
  `20261018T173735Z_36a6fb51-1034-4c77-ab47-b068ba947c2a_c0.9624.wav`.
- Logs: `podman logs radiobox-orchestrator` / `radiobox-wakeword` on the Pi, 2026-10-18 17:37–17:38Z.

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Decisions (Maz)

- **(a) Option 1: the satellite retracts its own promise.** When the satellite has played a
  deferred ack for a turn and that turn's `/listen` reply is a silent no-route, it plays its
  existing "I didn't catch that" cue. Rejected: `/cancel-ack` returning `already_fired` (a
  contract change plus a race) and sending the verifier score to retire the 0.80 gate (a contract
  change, and more no-route turns would speak after false wakes). The 0.80 gate stays as it is.
- **(b) Include the shopping-list pre-claim here**, as a second unit.

### Facts checked 2026-11-11

- The orchestrator never sees the verifier score; `/cancel-ack` returns a bare 202
  (`satellite/src/http_server.py:124`), so only the satellite knows the ack played.
- The cue already exists: `satellite/src/canned.py:235` `play_didnt_catch_that()` (used today on
  a VAD double-bail). The ack is fired in `satellite/src/ack.py:81` (`ack.fired_deferred`, logs the
  turn_id); `cancel_pending_ack` is at `ack.py:125`.
- A silent no-route reply is HTTP 200 `{ok:false, tool:null, result:{state:"no_speech"}, ...}`
  with **no** `tts` (the confident-wake case carries the spoken apology/teaching reply instead).
  Confirm the exact field the satellite can key on from the contract fixtures under
  `contracts/` or the orchestrator's `refused()` envelope before writing the test.
- The shopping-list fast path is one anchored regex,
  `crates/radiobox-orchestrator/src/skills/shopping_list.rs:46-47`:
  `(?i)^add (?P<item>.+?) to (?:the |my )?shopping list$`. It misses "put X on the shopping
  list", any leading noise, and possibly a trailing `.` (see unit 2, step 1).

### Unit 1 — satellite retracts a broken promise (`satellite/src/`)

- Track "a deferred ack fired for turn T" (per turn_id, not a global flag, so a previous turn's
  ack can't leak in).
- When the `/listen` reply for T arrives: if the ack fired for T **and** the reply is a no-route
  with no `tts` **and** it arms no follow-up window, play `play_didnt_catch_that()` and log
  `ack.retracted turn_id=<T>` (span or log line, greppable in Loki).
- Do nothing if the ack did not fire (the quiet path for a weak accidental wake stays quiet), if
  the reply carries speech, or if it arms a follow-up. A newer wake (higher epoch) cancels the
  retraction, the same supersede rule as the other cues.
- Keep the decision a pure function in `turn_policy.py` (facts in, action out) like the
  neighbouring rules; the loop only enacts it.
- Tests (pytest): the four cases above, plus supersede. Mutation-check: dropping the
  `ack fired` condition must red the "ack didn't fire, stays silent" test.

### Unit 2 — shopping-list pre-claim (`skills/shopping_list.rs`)

1. **First, a characterisation test with a real transcript shape.** Prod transcripts arrive with
   whisper punctuation (`"... on the shopping list."`). Prove whether today's anchored regex
   matches `add milk to the shopping list.` as `utt.text` reaches `match_regex`. If it doesn't,
   say so in Comments: the fast path may never have fired in prod, which changes how much this
   unit is worth and is worth knowing either way.
2. **Widen the grammar**, still deterministic, still `IntentVia::Regex`:
   - verbs `add` | `put`; prepositions `to` | `on` | `onto`; `the` / `my` optional; `shopping list`
     with optional trailing punctuation.
   - Up to **two** leading tokens of noise before the verb (a misheard wake phrase, e.g. "i always
     put bread on the shopping list" → item `bread`). Refuse the claim if any leading token is a
     negation (`don't`, `do not`, `never`, `not`) so "don't add milk to the shopping list" falls to the
     LLM as today.
   - Leave the scoped LLM path untouched for everything else.
3. Tests (unit, `shopping_list.rs`): both incident transcripts ("i always put bread on the shopping
   list." → `bread`; "jarvis, put eggs on the..." → no claim, it is truncated, which is
   `satellite-post-wake-endpointing/02`'s territory), `put X on my shopping list`, `add X onto the
   shopping list.`, three leading tokens → no claim, negation → no claim, and the existing
   `add … to …` cases unchanged. Multi-word items keep their words ("spaghetti and tomatoes").
4. If the picker/classifier corpus or the router tests assert that these phrasings reach the LLM,
   update them in the same commit and say which.

### Human check after the Pi deploy

- On a weak wake (or by dispatching with a low `wake_confidence` on the VM), a no-match command
  after "will do" now says "I didn't catch that"; Loki shows `ack.retracted`.
- "Put bread on the shopping list" lands on WhatsApp with `via=regex` on the turn.


## Comments

### 2026-11-11 (scratch-loop, opus-implementer + adversarial-critic) — Unit 1 landed

Unit 1 is implemented and all three critic findings are fixed. Unit 2 (shopping-list pre-claim) is not started.

- Reply shape: silent no-route = `result.state == "no_speech"` with no `result.tts` (matches orchestrator NoRouteResponse::Silent). A reply arms a window when `parse_follow_up_signal` returns a signal. No HTTP contract changes; `/cancel-ack` untouched.
- `turn_policy.py`: pure `decide_ack_retraction(...)` and `quiets_pending_ack(...)`.
- `ack.py`: per-turn_id fired record with a threading.Event set when the ack finishes; `take_ack_fired`; `cancel_pending_ack_for_turn` (turn-scoped, atomic).
- `dispatch.py`: `_settle_unkept_ack` (alsa mode only) cancels a still-pending ack on a silent no-route, waits up to 3 s for the ack to finish so the cue plays after it, re-checks the epoch (`ack.retraction_superseded`), else logs `ack.retracted turn_id=<T>` and plays `play_didnt_catch_that()`.
- Fixture mode is excluded so wake-word-loop spec.md:410 stays true; spec delta in `openspec/changes/satellite-retracts-unkept-ack/`.
- Rebutted: critic finding 1 (spoken-response/spec.md:141 needs MODIFIED delta). That line is a non-normative note with no exclusivity claim; the conflict at wake-word-loop spec.md:410 was resolved by gating to alsa mode. Avoids the openspec-archive wholesale-replace hazard. canned.py docstring updated.
- Tests: test_turn_policy.py (7 new) and test_ack_retraction.py (11 new). 19 mutations all red. Focused suites 120 passed; `make test-local` EXIT=0.
- Deferred: unit 2; live Pi validation after the next deploy.

### 2026-11-11 (scratch-loop, opus-implementer + adversarial-critic) — Unit 2 landed

Shopping-list pre-claim widened in `skills/shopping_list.rs`.

- Step 1 finding: the old regex `(?i)^add (?P<item>.+?) to (?:the |my )?shopping list$` cannot match "add milk to the shopping list." because of the trailing period, so the fast path most likely never fired on whisper-punctuated prod transcripts. Inferred from the `$` anchor; the old regex was not run.
- Grammar: `add`/`put`, then `to`/`on`/`onto`, optional `the`/`my`, optional trailing punctuation, up to 2 leading noise tokens. Still `IntentVia::Regex`.
- Critic major finding fixed: leading n't contractions ("i didn't", "i won't") were claimed as adds. `is_negation` now treats `never`, `not`, and any token ending in `n't` or `nt` as a negation. The apostrophe-less `nt` check also refuses words like "want"; that only sends the utterance to the scoped LLM, as before, so it errs safe.
- Tests: `negations_are_not_claimed` (extended: didn't, won't, can't incl. curly apostrophe, shouldn't, dont), `whisper_trailing_period_is_claimed`, `incident_transcript_with_two_leading_tokens_is_claimed`, `truncated_incident_transcript_is_not_claimed`, `put_on_my_and_add_onto_variants_are_claimed`, `three_leading_tokens_are_not_claimed`, `multi_word_item_keeps_its_words`.
- Mutation check: 7 mutations inside the diff, all red. Gate: `make test-local` exit 0.
- Step 4: no picker/classifier corpus or router test asserts these phrasings reach the LLM, so none changed.
- Critic findings rebutted: none. Deferred: none.
- Outstanding human step: Pi deploy, then the live checks listed under "Human check after the Pi deploy".
