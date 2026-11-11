# "Hey Jarvis, resume" misheard as "the job is resumed" / "it was you": resume silently lost

Status: code landed 2026-11-11, Pi live check outstanding ("Hey Jarvis, resume" after a pause; span shows via=regex, playback_control) — was: ready-for-agent (refined 2026-11-11, Maz — **option A: a short-utterance `resume` shortcut mapped to bare resume, no time bound, no corpus rows**; see "## Refined 2026-11-11" at the bottom) — was: needs-triage
Priority: medium (third sighting; the user gets silence or a teaching reply instead of their programme)
Reported: 2026-10-27
Reporter: Claude (14-day Pi log review with Maz)

## Sightings (Pi, UTC; ground truth = whisper-large on the NAS wake clip)

| When | Said | Prod ASR (whisper.cpp medium.en) | Outcome |
|---|---|---|---|
| 2026-10-10 16:29:47 | (resume, see README) | "the job is resumed" | weather, teaching reply |
| 2026-10-18 14:57:48 | "Okay Jarvis, resume." | "it was you." | aggregator fallthrough, teaching reply |
| 2026-10-27 18:11:59 | "Hey Jarvis, resume" (clip: "HR was resumed.") | "the job is resumed." | classifier → `weather` @ 0.80, scoped intent `ok:false`, silent |

Turn `adb5df76-d945-4e19-a107-9ee4596259c4` (10-27): Radio 4 had been stopped
10 min earlier (18:01 "stop playing").

## Two failures stacked

1. ASR: "Jarvis, resume" is a short utterance where "Jarvis" isn't recognised,
   so wake-strip leaves "the job is" in place (`stripped=false`).
2. Routing: the picker classifier sends "the job is resumed." to `weather` at
   0.80 — the same "weather as a sink for garbled text" pattern as
   `corpus-replay-per-quant-ci-gating` (help questions → weather @ 0.94). A
   transcript containing "resume(d)" with paused/stopped playback is a strong
   playback-control signal that a regex pre-claim could take
   (deterministic pre-claims are the established fix for ASR-shape drift).

## Questions for triage

- Pre-claim `\bresum(e|ed|ing)\b` → playback-control resume when something is
  paused/stopped within N minutes? Risk: false wakes during speech containing
  "resume".
- Add classifier corpus rows ("the job is resumed" → playback-control) so the
  weather sink weakens?

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Decision (Maz): option A

A deterministic shortcut in the playback-control skill: a **short** utterance containing the
word `resume` / `resumed` / `resuming` does exactly what a bare "resume" does. No
"paused/stopped within N minutes" bound; no picker corpus rows (the shortcut runs before the
picker, so the weather sink never sees these).

Why no ASR replay first: the large-v3 ground truth on the NAS clips also mishears "Jarvis" ("HR
was resumed."), so the prod ASR change will not fix the wake strip. But the word `resume(d)`
survives in the sightings, which is all this shortcut needs.

### Facts checked 2026-11-11

- Resume patterns are whole-utterance anchored: `PLAYBACK_PATTERNS` in
  `crates/radiobox-orchestrator/src/skills/playback_control/mod.rs` (~79–92): `^resume$`,
  `^resume (?:the )?bbc$`, `^resume (?:the )?radio$`, `^resume spotify$`. `match_regex` (~179) runs
  them over `normalise_utterance(&utt.text)`.
- That table is deliberately all anchored so the early playback slot "cannot steal partial-match
  content utterances from BBC/Spotify" (comment above the volume patterns). The new rule is the
  first unanchored one, so it has to be fenced (below).
- Bare resume (`PlaybackAction::Resume` → `playback_ops/resume.rs`) resumes whatever played this
  session and already handles "nothing to resume" (`resume.rs:48`), so no new target logic is needed.

### Scope (one unit)

1. **Failing tests first** (unit, playback-control): the three sighting transcripts as `utt.text`
   (with punctuation) → `PlaybackAction::Resume`:
   - `the job is resumed.`
   - `HR was resumed.`
   - (the 10-18 transcript "it was you." has no `resume` token: assert it does **not** claim; it is
     out of reach for any text rule, and the test records that.)
2. **Rule**, appended **after** every existing pattern (anchored patterns win, so "resume spotify"
   stays `ResumeProvider`):
   - the normalised utterance has **≤ 5 words** and contains `resume|resumed|resuming` as a whole
     word;
   - and does **not** start with `play`, and contains no negation (`don't`, `do not`, `not`,
     `never`), so "don't resume" and content requests are left alone;
   - → `PlaybackAction::Resume`.
   Implement it as a `mk_dyn` handler or a dedicated last-resort check in `match_regex`, whichever
   keeps the table's "anchored" comment truthful; update that comment to name the one fenced
   exception and why.
3. **Negative tests:** "resume spotify" → `ResumeProvider(Spotify)` (unchanged); "talks resumed
   today in geneva after the break" (7 words) → no claim; "don't resume" → no claim; "play resume
   radio" → no claim; existing playback-control tests unchanged.
4. Mutation-check: dropping the word-count fence reds the 7-word test; dropping the rule reds the
   sighting tests.
5. If router/picker tests assert that any of these transcripts reach `weather`, update them in the
   same commit and say which.

### Human check after the Pi deploy

"Hey Jarvis, resume" after a pause resumes, including when the transcript comes out garbled (check
the `voice.intent` / `orch.recv` span shows `via=regex`, `playback_control`).

## Comments

- 2026-11-11 (scratch-loop, opus-implementer + adversarial-critic): Landed the fenced short-utterance resume shortcut. It is the one deliberately unanchored rule, appended last in PLAYBACK_PATTERNS in playback_control/mod.rs: at most 5 words, whole-word resume/resumed/resuming, no leading `play`, no negation, and fence words (bbc/spotify/radio/timer/timers) so provider requests and TimerSkill's `resume the timer` stay with their owners. Critic found two issues, both fixed. (1) "resume the timer" was stolen from TimerSkill; fixed with the timer/timers fence, router-level test first. (2) The http_listen fuzzy-strip test could no longer detect a broken strip; re-targeted to "my job is louder." (volume_up with strip, ollama_unreachable without).
  Tests: skills::router_tests::short_resume_shortcut_leaves_resume_timer_to_timer_skill; skills::playback_control::tests::short_resume_shortcut_fences; skills::playback_control::tests::short_resume_sightings_claim_bare_resume; tests/http_listen.rs::listen_wakeword_fuzzy_strip_reaches_playback_regex_not_raw_transcript.
  Mutations (all red): strip_fuzzy_wake_prefix disabled, timer fence dropped, word bound 5 to 50, `play` guard removed, negation removed, rule returns None. Gate: make test-local exit 0. Decision for resume_provider_rejects_overreach: option (b), provider-word fence keeps "resume the bbc news" unclaimed. Deferred: Pi deploy and the live human check; the "it was you." sighting is out of reach of any text rule.
