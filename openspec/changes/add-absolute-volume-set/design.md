## Context

Volume control today is fully relative: `PlaybackAction::{VolumeUp, VolumeDown}` are bare enum variants, dispatch hardcodes `±10`, and the resolver shells `amixer sset Master 10%+` or `10%-`. Path is provider-agnostic per playback spec §D9 — both Spotify and BBC collapse to the host ALSA mixer, no Spotify Web API volume call. There is no read-modify-write race because everything is a relative delta against live mixer state.

This change adds an absolute-set path so the user can say "set volume 7" and land directly at 70% regardless of current state. The whole pipeline already exists end-to-end; the new path threads a new shape through it.

Affected surfaces:
- Voice: `crates/radiobox-voice/{types,tools,eval}.rs`
- Orchestrator dispatch: `crates/radiobox-orchestrator/src/skills/playback_control/volume.rs`
- Playback ops: `crates/radiobox-orchestrator/src/playback_ops/volume.rs`
- Resolve client: `crates/radiobox-orchestrator/src/resolve/host_volume.rs`
- Resolver: `resolver/src/hostVolume.ts` and the route wiring for `/volume/host`

## Goals / Non-Goals

**Goals:**
- Spoken `set volume 0..10` lands at the corresponding host ALSA percent in one turn.
- Both digit (`7`) and word (`seven`) forms recognised — Whisper renders single-digit numbers inconsistently.
- Backwards-compatible extension of `POST /volume/host` (existing `{ delta_percent }` callers unchanged).
- Silent on success — preserve the existing rule that the audible change is the confirmation.
- Out-of-range levels (e.g. `set volume 50`, `set volume -1`) return a graceful refusal envelope.

**Non-Goals:**
- Mute / max / full-volume aliases. Easy follow-up, but distinct phrasings and not asked for.
- Relative-by-N (`louder by 2`). Would require a different ResolvedCommand shape.
- Spoken confirmation when idle. Acknowledged as a gap; deferred to keep this change minimal.
- Per-source perceptual loudness recalibration. Existing pinned baselines (librespot 100, mpv 100) untouched.
- Recurving the 0-10 → 0-100 mapping. Ship linear; tweak later if the kitchen rig feels top-heavy.

## Decisions

### Linear `level × 10` mapping (not curved)

`0..10` maps to `level * 10` for `0..100` host percent.

**Why linear over curved.** amixer's `%` scale is dB-linear in practice — so a perceptually-linear UX would actually need a curved mapping (e.g. exponent ~1.4). But:
- Without lived experience on the kitchen rig, the right curve is a guess.
- Linear is trivially explainable ("seven means seventy").
- A future change can swap the mapping without touching the protocol, the voice surface, or the spec scenarios (only the dispatch arithmetic).

If the family ends up bunching "useful" volume into 3-5 because higher values are too loud, we recurve. Until then, simplest wins. (Memory: [[feedback_no_overengineering]].)

**Alternatives considered:**
- *Exponent curve (e.g. `(level / 10) ^ 1.4 * 100`)*. Better perceptual feel but no evidence we need it yet.
- *Lookup table per level*. Most control, but premature calibration.

### Extend `POST /volume/host` rather than add a new endpoint

Body becomes a discriminated union: `{ delta_percent: i32 }` OR `{ absolute_percent: 0..=100 }`. Resolver picks the branch and shells `amixer sset Master <N>%` for absolute.

**Why.** The endpoint already owns the host mixer; the only difference is amixer's syntax (`70%` vs `10%+`). Splitting into `/volume/host/absolute` would force two route handlers and two client functions for one mixer.

**Alternatives considered:**
- *New endpoint `/volume/host/absolute`*. Cleaner shape per request, more code per side, no real benefit.
- *Computed-delta from current* (orchestrator reads then writes `current + (target - current)`). Reintroduces the exact read-modify-write race that the existing spec calls out and avoids. Hard no.

### `PlaybackAction::VolumeSet(u8)` — first payload-bearing variant

The `PlaybackAction` enum is currently bare variants. `VolumeSet` needs the level, so it carries it as a `u8` payload.

**Why payload, not a side-channel field on `ResolvedCommand`.** Keeps the action self-contained. The match arms that already exhaust on `PlaybackAction` need to handle the new variant; the level lives where the action lives.

The `u8` is unvalidated at the type level (range check happens in dispatch). Could be a newtype `VolumeLevel(u8)` enforcing `0..=10`, but for one field that flows immediately into validation, that's overkill. (Memory: [[feedback_no_overengineering]].)

### Regex on the fast path, accepting digit and word forms 0-10

Pattern (anchored, after wake-strip): `^(set (the )?)?volume( to)? (?P<lvl>(10|[0-9]|zero|one|two|three|four|five|six|seven|eight|nine|ten))$`

Level extraction lives in `tools.rs` (the regex matcher), which already does small-vocab number parsing for other skills. Word → digit done with a tiny inline map.

**Why regex not LLM.** Phrasings are regular; the picker-as-overlay rule (memory: [[feedback_picker_as_overlay_not_replacement]]) says the fast path stays fast.

**Why not also accept `0..100`.** Out of scope by user choice — 0-10 is the spoken UX, 0-100 is awkward to say. If someone says "volume 50" it falls through to the out-of-range refusal.

### Out-of-range → graceful refusal envelope

Levels outside `0..=10` (e.g. parsed as `12` or negative) return `ok: true` with `result.status == "level_out_of_range"` and spoken text like "volume goes from zero to ten". Matches existing refusal pattern (e.g. BBC `next` → "there's nothing to skip on the radio").

**Why `ok: true` not `ok: false`.** Convention: heard-but-declined returns `ok: true` with a `status`. `ok: false` is for failures (resolver down, mixer error).

### Silent on success (unchanged from existing rule)

No Piper, no canned ack on a successful set. The mixer change is audible. Idle-state gap is acknowledged as a known limitation.

### Provider-agnostic dispatch (unchanged from existing rule)

`current_provider` is read for envelope labelling only, not for routing. Same as `volume_up` / `volume_down`.

## Risks / Trade-offs

- **[Risk] Linear mapping feels top-heavy on the kitchen rig.** → Mitigation: this is purely an arithmetic change in `dispatch_volume` (or its new sibling); recurve in a follow-up change without touching protocol or spec.
- **[Risk] Whisper renders "set volume seven" with punctuation or filler ("set volume, seven").** → Mitigation: wake-phrase strip already handles leading punctuation; the regex tolerates optional whitespace, and the corpus question (memory: [[feedback_picker_corpus_actual_family_phrasings]]) gets answered after a day of real use.
- **[Risk] "Volume 0" is effectively mute — and the user can't easily get back if they don't realise.** → Mitigation: `louder` from 0 → +10% via the existing delta path lands at 10%. No special case needed; documented in the spec scenario.
- **[Trade-off] Idle-state silence (no audible feedback when nothing is playing).** Accepted to keep the silent-on-success rule consistent. Follow-up if the family complains.
- **[Trade-off] Backwards-compat extension means the resolver route handler does a discriminator check.** Tiny code cost, big interop win — existing `{ delta_percent }` callers don't change.
