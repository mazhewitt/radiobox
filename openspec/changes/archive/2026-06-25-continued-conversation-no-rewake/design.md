# Design — continued conversation (no-rewake follow-up + BBC "ask again")

This change activates the conversational fields Change 1 (`reify-conversation-entity`)
landed dormant. The end-state struct, the two-axis identity model (`session_id` =
"same conversation?", `epoch` = "does this supersede?"), and the bi-homed
orchestrator/satellite split are already specified in that change's `design.md` and
in `.scratch/conversation-state-object/DESIGN.md`. This document covers only what
Change 2 turns on.

## What Change 1 left dormant

| field / type                         | state after Change 1                  | Change 2 activates                                  |
| ------------------------------------ | ------------------------------------- | -------------------------------------------------- |
| `Conversation.pending`               | present, always `None`                | populated when a skill opens a window               |
| `Conversation.phase`                 | `Idle` / `Active` only                | reaches `AwaitingFollowUp`                          |
| `Conversation.deadline`              | present, unused                       | set to the follow-up window expiry                  |
| `Clarification` (`conversation.rs`)  | placeholder `{ prompt: String }`      | expanded to the full payload (below)               |
| `Phase::AwaitingFollowUp`            | `#[allow(dead_code)]`, never reached  | reached on a clarifying outcome                     |
| satellite `expecting_followup`       | not present                           | mirrored scalar + `followup_window_ms` (duration)  |

## The decision logic (the payoff)

A captured utterance arrives carrying its `epoch`. The unified match from the
end-state sketch — Change 2 adds the first branch:

```
  phase == AwaitingFollowUp && now < deadline:               [THIS CHANGE]
      layered resolution of the captured reply (in order):
        1. dismissal phrase ("nothing"/"not that"/"never mind"/…)
                     → close window, brief ack, run NOTHING       (rejection ✓)
        2. confident COMPLETE command on its own ("play Billie
           Eilish on Spotify") → new turn, epoch++, supersede
           the pending question                                  ("even worse" case ✓)
        3. bare fragment the context disambiguates ("Radio 4")
                     → run the implied action, new turn, epoch++  (family's feature ✓)
        4. none of the above (cross-talk / unparseable / low-conf)
                     → DISCARD silently, window stays open        (kitchen cross-talk ✓)

  wake-initiated (new session):                               [Change 1, shipped]
      coalesce vs supersede ...

  any play/response with epoch < active_epoch:                [Change 1, shipped]
      → dropped at the satellite
```

The false-trigger guard for the open no-wake mic is no longer "must match a fixed
candidate list" but **"must be a dismissal, a confident complete command, or a known
in-context answer"** — step 4 drops everything else. This is necessary because the BBC
clarify prompt *"what would you like to play?"* is an **open** question: its valid
answer space is *any play intent*, not a closed station list, so a full command
("play Billie Eilish on Spotify") is a legitimate answer, not cross-talk. A strict
candidate-only gate would silently drop it — the exact "even worse" failure the
family flagged.

## Layered follow-up resolution (the four user behaviours)

The family named four ways a user reacts to "I didn't find that — what would you like
to play?". The layered order above maps to them:

| user reaction                              | class | handling                                              |
| ------------------------------------------ | ----- | ----------------------------------------------------- |
| "nothing" / "not that" / "never mind"      | 1     | dismissal → close, brief ack, run nothing             |
| "Play Billie Eilish on Spotify" (no wake)  | 2     | confident complete command → run, supersede pending   |
| "hey jarvis play Billie Eilish on Spotify" | 2*    | wake phrase stripped → falls to class 2 → run          |
| "Radio 4" (the happy path)                 | 3     | bare fragment, context-disambiguated → run implied     |
| TV chatter / mumble / silence              | 4     | discard, window stays open until deadline             |

**Dismissal vocabulary (class 1).** A small fixed set, not a single phrase:
"nothing", "no", "not that", "never mind", "forget it", "leave it", "don't worry".
**`stop`/`cancel` are deliberately NOT in this set** — they are real
playback-control commands resolved by the source-independent stop pre-check that
runs *before* dismissal matching (see "Window lifetime, the stop/dismissal pre-check"
below). Treating them as dismissals would leave ducked playback running.
Matched ASR-first (cheap, anchored), before any LLM parse. On a dismissal the window
closes and the device plays a brief canned ack ("okay") so the user knows they were
heard — distinct from a *silent* timeout close (see disengagement below), because the
user actively spoke and silence here invites a louder repeat.

## Routing — the `ContinueConversation` skill (decides; the picker extracts)

Classes 2–4 are driven by one **`ContinueConversation` skill**. It is NOT a regex-claimed
peer in the picker-advertised set — a follow-up is claimed by *state*
(`phase == AwaitingFollowUp`), not by what the words look like — so the `source=follow_up`
branch invokes it directly with `pending` in scope. It makes ONE narrow Gemma call, and
the single most important property is that **this call is a *decider*, not an *extractor***:
it never emits a tool call or extracts arguments. That is what keeps it off the nvfp4
failure mode (`gemma-nvfp4-think-false-hallucination`: an over-loaded scoped call that
mis-extracts). It returns a small constrained decision:

```
ContinueConversation(pending.prompt_spoken, pending.candidates[], reply) -> one of:
    answer{ candidate_id }   // reply selects an offered candidate  (only when candidates non-empty)
    command                  // reply is a fresh, self-contained command  (route the RAW text onward)
    unrelated                // neither — discard
```

Routing of each decision:

- **`answer{id}`** → run the implied action via the **originating skill** (`pending.skill`)
  using the chosen candidate. `id` must come from the closed `candidates` set, so the model
  cannot invent a station. This is class 3 ("the omnibus one", "Radio 4" when candidates
  are present).
- **`command`** → route the **raw utterance back through the picker** → scoped dispatch,
  exactly like a wake turn. The picker re-classifies ("play Billie Eilish on Spotify" →
  spotify) and the scoped call does the actual arg extraction with its own diet prompt. This
  is class 2 — and it answers your question directly: *a topic-change command goes back to
  the picker.*
- **`unrelated`** → discard (class 4).

**The decider does not extract; the extractor does not decide.** Splitting the two means
neither Gemma call is over-loaded: the decision call sees a tiny closed output space, and the
existing scoped diet prompts do the extraction they already do well.

**Open vs closed answer space.** `ClarificationKind` controls whether `answer{id}` is even on
the menu: a *closed* prompt (`WhichStation`/`PickFrom`, from `UnresolvedEntity` with a known
tool) carries `candidates`, so `answer{id}` is available. An *open* prompt (`RepeatThat` /
"what would you like to play?", from `NoToolCall` or a total mishearing) carries no
candidates, so the decision collapses to `command` vs `unrelated` — which is exactly right:
any play intent → `command` → picker.

**The open-mic guardrail — picker-confident-or-discard, NO aggregator net.** A normal wake
turn whose picker returns `InvalidResponse` falls through to the *aggregator fallthrough*
(broad tools, "unclear intent" handling). A `command`-decision follow-up does NOT get that net:
if the picker does not confidently pick, or the scoped dispatch comes back `NoToolCall`/
low-confidence, the follow-up is **discarded**, not handed to the aggregator. Rationale: a wake
turn carried an explicit wake word (the user addressed the device); an open-mic follow-up did
not, so it must clear a *higher* bar (confident pick + successful scoped extraction) and is
dropped otherwise. This is the property that stops ambient speech the decider loosely tagged
`command` from being acted on.

**Re-wake during the window.** OpenWakeWord need NOT run concurrently in the first cut: an
explicit "hey jarvis …" into the open window is captured as audio, the existing wake-phrase
strip removes the prefix, and the remainder flows through the `command` path. So re-wake "just
works". (Keeping OWW live for a cleaner barge-in `session_id` boundary is a deferred
refinement.)

**Residual risk (accepted, watched).** The decider could tag a directed-sounding overheard
command (e.g. from the TV) as `command` during the ~5 s window. Bounded by: window opens only
after a (rare) failure, short deadline, and the picker-confident-or-discard guard above (the
overheard phrase must ALSO confidently route + extract). The fallback if it bites is to require
re-wake for topic changes, or add a confidence floor to the decider.

## Window lifetime, the stop/dismissal pre-check, and what consumes the round

Two subtleties the routing above glosses, both of which the tests must pin down:

**The window spans multiple captures until the deadline.** A follow-up window is the
period `[open, deadline]`, not a single capture. Within it the satellite may
capture-and-dispatch several utterances: a class-4 discard (cross-talk) keeps the window
open and the satellite re-arms (response carries `expecting_followup=true` again, same
absolute `followup_deadline`), so a real answer spoken *after* some kitchen noise still
lands. Only a class-1/2/3 resolution (or the deadline) closes it. Therefore **a discard
does NOT consume the round** — `rounds_used` counts *resolved* follow-up turns and is
capped at 1; cross-talk does not burn the user's one shot. One-hop means a *resolved*
follow-up turn's own outcome never re-opens a further window, not that the window is
single-capture.

**The ASR-first pre-check runs before the decider, and resolves the stop/dismissal
conflict.** `stop`/`cancel` are real playback commands, not window-dismissals — and the
existing `speech-understanding` requirement "Stop utterances resolve source-independently
while playback is active" already owns them. So the `source=follow_up` branch does a
closed-set ASR-first pre-check *before* invoking the decider, in order:
1. **Source-independent stop / playback-control** → honour via the existing stop path
   (stops the ducked prior playback) AND close the window. Never treated as a dismissal,
   never sent to the decider.
2. **Pure dismissal** (`nothing`, `no`, `not that`, `never mind`, `forget it`, `leave it`,
   `don't worry` — **not** `stop`/`cancel`) → close the window, brief ack, run nothing.
Only what survives both falls through to the decider. This keeps the most common and most
safety-critical replies (stop, "nothing") off the LLM path entirely.

## The expanded `Clarification`

Change 1's placeholder carries only `prompt`. Expand it to the design shape so the
gate has something to match against and Change 3 has the skill prior to consume:

```rust
struct Clarification {
    skill: SkillId,            // originating skill → the last-turn-skill prior (Change 3)
    kind: ClarificationKind,   // WhichStation | WhichProgramme | PickFrom | RepeatThat
    candidates: Vec<Candidate>,// resolved options to match the reply against (may be empty)
    original_query: String,    // "the archers omnibus" — the thing that failed
    prompt_spoken: String,     // "I didn't find that, what would you like to play?"
    rounds_used: u8,           // first cut caps at 1 — pingpong guard
}
```

`pending` is `Some(Clarification)` ⇔ `phase == AwaitingFollowUp`. The two are set and
cleared together under the single `Mutex<Conversation>` lock domain Change 1
established, so there is no second consensus to hand-roll.

## The per-skill follow-up contract

A skill opts a turn into a follow-up by returning, alongside its outcome, a window
duration and the clarification payload. Concretely: `SkillOutcome` (today at
`crates/radiobox-voice/src/skill.rs:89`) gains an optional follow-up descriptor —
`follow_up: Option<FollowUp>` where `FollowUp` carries `window_ms` and the
`Clarification`. `None` → today's behaviour exactly (back to wake-listening). This is
the field the `continued-conversation-no-rewake` triage confirmed is missing.

The router, on a `Some(follow_up)` outcome: sets `pending` + `deadline`, transitions
`phase` to `AwaitingFollowUp`, speaks the prompt, and pushes `expecting_followup=true`
+ `followup_deadline` down to the satellite.

**Spec hygiene**: `SkillOutcome` / `FollowUp` are implementation components, so they
live here in `design.md` and in `tasks.md`, NOT in the capability specs (per the
project convention "specs describe user-facing capabilities, not implementation
components"). The specs describe the *behaviour* — a window opens, a reply resolves
in context — not the struct that carries it.

## The satellite no-wake capture path

The reflex mirror gains two scalars (pushed down one-way, never the source of truth):

```python
expecting_followup: bool     # re-arm capture WITHOUT wake until the deadline
followup_window_ms: int      # a DURATION, not an absolute deadline (see below)
```

**Contract reconciliation (decided during impl, see tasks.md 2.2/4.1).** The signal
the orchestrator pushes is a *duration* (`followup_window_ms`), NOT an absolute
deadline. The two boxes keep independent monotonic clocks, so the satellite
localizes its own deadline as `monotonic_now() + window_ms` on receipt; the
orchestrator keeps its own `Instant` deadline for server-side expiry. (Earlier
drafts of this doc wrote `followup_deadline_ns` — superseded.)

In `run_loop`, after a dispatch whose response set `expecting_followup`, the satellite
re-arms a VAD-endpointed capture *without* running OpenWakeWord, bounded by the
localized deadline. A captured reply is dispatched to `/listen` with
`source=follow_up` and the originating epoch. On the deadline with no speech, the
satellite reports a follow-up timeout and returns to wake-listening.

This is a **new dispatch path** through the same loop the four-dispatch-paths refactor
restructures — hence the sequencing dependency. Landing it before the refactor would
mean rebasing it onto a moved loop.

`source=follow_up` is one hop only: a `/listen` that arrived as `source=follow_up`
never itself opens another follow-up window (`rounds_used` is already 1). This is the
infinite-chain guard, enforced both satellite-side (don't re-arm on a follow-up
dispatch) and orchestrator-side (`rounds_used` cap).

## First consumer — BBC clarify-on-failure

The scoped BBC dispatch already classifies its failures as `VoiceError` variants
(`crates/radiobox-voice/src/types.rs`): `NoToolCall`, `BadArgument`,
`UnresolvedEntity`. `skills/bbc.rs` already keys on `UnresolvedEntity`. A
`dispatch_with_clarification(fut)` helper wraps the scoped LLM dispatch: on those
recoverable variants it builds a `Clarification` (kind chosen by the failure variant —
`UnresolvedEntity` with a known tool → `WhichStation` + the resolved station
`candidates`; otherwise `RepeatThat`, open, no candidates) and returns a `SkillOutcome`
with `follow_up: Some(..)`. The BBC skill does NOT itself handle the reply — the reply
goes through the `ContinueConversation` skill (above): an `answer{id}` re-enters the BBC
scoped dispatch with the chosen station; a `command` (the user pivoted, "play Billie
Eilish on Spotify") routes through the picker to whatever skill claims it; `unrelated`
is discarded. Capped at one round; a second failure returns the existing terminal error
(no second window).

This is folded into Change 2 rather than split out because the re-armed mic is
untestable end-to-end without at least one skill that uses it.

## Open product decisions (recommendations — confirm in implementation)

The end-state sketch deferred these to the per-change design step. Recommendations:

- **Disengagement on `deadline` expiry vs explicit dismissal**: two distinct closes.
  A *timeout* (user said nothing) → **silent close**, no TTS/chime — least surprising
  on a device the user likely walked away from. An *explicit dismissal* (class 1, the
  user spoke "nothing"/"not that") → **brief canned ack** ("okay") so they know they
  were heard and don't repeat themselves louder.
- **Trigger surface**: **only-after-failure** — confirmed as the first cut in the
  scratch. Safe (rare mic-open), and the BBC consumer exercises exactly this path.
  After-every-successful-turn (chatty, higher false-trigger risk) is deferred.
- **Ack on barge-in / supersede**: recommend **deferring** the explicit "I heard you"
  ack to Change 3 — the epoch gate from Change 1 already silences the superseded
  turn, so correctness does not depend on it; it is a polish item.
- **Follow-up resolution strictness — DECIDED (layered resolve)**: not a strict
  candidate-only gate. The reply is resolved by the four-class order above (dismissal
  → confident complete command → in-context fragment → discard). A confident complete
  command runs even when it does not answer the question, because the BBC clarify
  prompt is open ("what would you like to play?") and silently dropping a clear
  command is the worst outcome. The residual false-trigger surface this opens (class
  2 on overheard TV speech) is accepted for the first cut and watched in testing; the
  soft-prior picker (re-running the classifier with `skill` as a prior) remains
  Change 3's job.

## Decisions inherited from Change 1 (not re-litigated)

- **Epoch granularity: per turn** — so a mid-session barge-in supersedes a follow-up.
- **Bounded session: original turn + at most one follow-up** (`rounds_used` ≤ 1).
- **Single-slot `Mutex<Conversation>`** — one shared device, one conversation.
- **Satellite mirrors `epoch` only** for liveness; `expecting_followup` /
  `followup_deadline` are the only *new* mirrored scalars, and they too are pushed
  one-way and never decide semantics.
