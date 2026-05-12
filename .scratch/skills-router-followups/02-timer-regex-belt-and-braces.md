# TimerSkill: add belt-and-braces regex for "set timer X seconds"

Status: ready-for-agent
Reported: 2026-05-12
Reporter: mazda
Source: UTM smoke test surfaced the gap — "set timer 10 seconds" missed regex, fell through to LLM, audio-path refused

## Symptom

Wake-word turn `9a5791fa` on UTM:

```
ASR:      transcript="set timer 10 seconds." (78ms, clean)
Router:   no closed-vocab skill matched
Fallthrough: BbcSkill, gemma audio path
LLM:      voice.intent dur_ms=918, ok=false
Outcome:  user heard the error TTS
```

## Files

- [crates/radiobox-orchestrator/src/skills/timer.rs](../../crates/radiobox-orchestrator/src/skills/timer.rs) — `TIMER_PATTERNS`

## Problem

The current "set" pattern requires either `<duration> timer` or `timer (for|of) <duration>`:

```rust
mk(
    r"^(?:set|start) (?:a |the )?(?:(?P<dur1>.+?) timer|timer (?:for |of )(?P<dur2>.+))$",
    |c| { ... }
)
```

Phrases that don't match:
- "set timer 10 seconds" — missing "for"/"of" between "timer" and "10 seconds"
- "set timer 5 minutes" — same
- "start timer 30 secs" — same

These all naturally read like a timer command, but they fall through to the LLM. The LLM-fallthrough path is slower (~900ms warm, more cold) and currently flaky (gemma audio path can refuse — see issue `voice-uses-audio-not-asr-transcript`). Closed-vocab fast-path is the right tier for this.

## Fix

Add a third permissive pattern to `TIMER_PATTERNS` covering bare `<set|start> timer <duration>`:

```rust
mk(
    r"^(?:set|start) (?:a |the )?timer (?P<dur>.+)$",
    |c| {
        let dur = c.name("dur")?.as_str();
        let secs = parse_duration(dur)?;
        Some(ResolvedPlayable::StartTimer { duration_secs: secs })
    },
),
```

Order matters in `TIMER_PATTERNS`. The new pattern must come AFTER the existing "set <duration> timer / timer for <duration>" pattern, because the existing one has the more-restrictive structure (with the literal "timer" word after the duration phrase). Putting the permissive one first would shadow it.

Actually — the existing pattern is `(?:(?P<dur1>.+?) timer|timer (?:for |of )(?P<dur2>.+))`. The first alternative `(?P<dur1>.+?) timer` would consume "set 10 timer" if such a phrase existed, but more importantly it expects the duration to appear BEFORE "timer". So "set timer 10 seconds" can't match this — there's nothing before "timer" except "set". The two patterns don't overlap; either order works.

## Tests

Add to `timer.rs` test module:

```rust
#[test]
fn try_match_recognises_bare_set_timer_duration() {
    let skill = TimerSkill::new();
    let m = skill.try_match(&Utterance::text("set timer 10 seconds")).expect("should match");
    let payload = m.downcast_ref::<TimerMatch>().expect("payload");
    assert!(matches!(
        payload.resolved.playable,
        ResolvedPlayable::StartTimer { duration_secs: 10 }
    ));
}

#[test]
fn try_match_recognises_start_timer_30_secs() {
    let skill = TimerSkill::new();
    let m = skill.try_match(&Utterance::text("start timer 30 secs")).expect("should match");
    let payload = m.downcast_ref::<TimerMatch>().expect("payload");
    assert!(matches!(
        payload.resolved.playable,
        ResolvedPlayable::StartTimer { duration_secs: 30 }
    ));
}
```

## Effort

One-liner + 2 tests. ~10 minutes.

## Related

- `.scratch/voice-uses-audio-not-asr-transcript/01-shopping-list-oat-milk-mistranscribed.md` — the LLM-audio path is unreliable. The TimerSkill regex gap is one symptom; fixing the regex avoids the LLM hop entirely. The other fix (prefer transcript over audio when both present) addresses the LLM-side reliability across all skills.

## Out of scope

- Other LLM-only paths (search queries, BBC programme picks) where the natural phrasing has many degrees of freedom — those will keep going through the LLM, and the fix is the audio/text preference change, not new regex.
