# DESIGN — the Conversation state object (end-state sketch)

> Status: design sketch, not yet a spec. Captured 2026-06-16 from an `/opsx:explore`
> session. The authoritative version becomes `design.md` when Change 1 is promoted
> to `openspec/changes/<name>/`. See [README.md](README.md) for the change
> decomposition.

## The problem in one paragraph

Radiobox has no first-class object for "the conversation in progress." A turn exists
only as (a) a transient flow of pure decisions on the satellite (`turn_policy.py`),
(b) a token + an intent enum on the orchestrator (`ListenWindow`), and (c) a
write-only trace label (`turn_id`, stamped but never *read to decide*). Two needs
bottom out in that absence: overlapping responses (nothing owns *which turn is
live*) and contextual follow-ups (nothing owns *what we were talking about*). This
sketch reifies the entity once, so both fall out as branches of the same match.

## The keystone: two identity axes, not one

```
  session_id  →  "is this the SAME conversation?"   (dedup, context-carry, ownership)
  epoch       →  "does this SUPERSEDE that?"         (liveness, override, playback gate)

      follow-up reply   = SAME session_id, NEW epoch   → continuation (carry context)
      barge-in wake     = NEW  session_id, NEW epoch   → override (drop the old)
      buffered echo     = (no new session at all)      → killed at satellite (queue flush)
      same-intent retry = SAME session_id, status-dep  → coalesce or run
```

`listen_token` today tries to be both at once and is neither well. Splitting the
axes turns override / continuation / dedup from races into table lookups.

## Bi-homed by necessity

The entity cannot live in one place. The **semantic half** (identity, utterance,
status, resume intent, dedup, context) wants a single owner — the orchestrator (it
has the resolver, the LLM, the transcript). The **reflex half** (current epoch, the
live playback handle, the capture queue) *must* live on the satellite, because
muting the speaker on barge-in cannot wait for a round-trip. The art is making the
split a **one-way contract**, not two mutable copies racing.

```
   ORCHESTRATOR (owns Conversation)              SATELLITE (reflex mirror)
        │   push: {epoch, expecting_followup,        │
        │          deadline}  ───────────────────────►  re-arm mic / gate playback
        │                                              │
        │   ◄── report: {wake | captured(wav,epoch)   │  facts, never decisions
        │              | followup_timeout} ───────────┤
```

## The semantic object (orchestrator, Rust)

A single slot — one shared device = one conversation. (Multi-zone later = a map
keyed by zone; deferred.) This **absorbs** today's `ListenWindow` fields, so liveness
+ resume + context share one lock domain instead of hand-rolling consensus per facet.

```rust
struct Conversation {                  // ServerState holds Mutex<Conversation>
    // ── identity ─────────────────────────────────────────────
    id: SessionId,                     // new on wake; survives follow-up turns
    epoch: Epoch,                      // u64, monotonic, bumped PER TURN at wake-detect;
                                       //   the override/liveness token the satellite gates on

    // ── lifecycle ────────────────────────────────────────────
    phase: Phase,                      // Idle | Active{turn_id} | AwaitingFollowUp
    deadline: Option<Instant>,         // follow-up window expiry → disengagement/TTL

    // ── duck/resume facet (ABSORBED from ListenWindow) ───────
    playback: PlaybackIntent,          // Idle | Playing | ListenDucked{prior,token} | UserStopped
    chime_ducked: bool,

    // ── the "with context" payload — Some ⇔ AwaitingFollowUp ─
    pending: Option<Clarification>,

    // ── dedup / coalesce evidence ────────────────────────────
    last_turn: Option<TurnEcho>,
}

enum Phase {
    Idle,
    Active { turn_id: Uuid },          // a turn is in flight (capture → ASR → resolve → speak)
    AwaitingFollowUp,                  // mic re-armed, no wake needed, pending is Some
}

struct Clarification {                 // this is literally "listen WITH context"
    skill: SkillId,                    // originating skill → the last-turn-skill prior (Change 3)
    kind: ClarificationKind,           // WhichStation | WhichProgramme | PickFrom | RepeatThat
    candidates: Vec<Candidate>,        // resolved options to match the reply against (may be empty)
    original_query: String,            // "the archers omnibus" — the thing that failed
    prompt_spoken: String,             // "I didn't find that, what would you like to play?"
    rounds_used: u8,                   // first cut caps at 1 — pingpong guard
}

struct TurnEcho {                      // the transient {utterance, status, t} that was missing
    utterance: String,                 // normalized transcript
    outcome: TurnOutcome,              // Resolved | Failed(kind) | Clarifying
    at: Instant,
}
```

### Why each field exists

| field       | the requirement it exists for                                |
| ----------- | ------------------------------------------------------------ |
| `id`        | "same conversation?" — context-carry + dedup scoping         |
| `epoch`     | override/liveness — the one scalar the satellite mirrors      |
| `phase`     | am I expecting a follow-up right now (no wake needed)?        |
| `deadline`  | disengagement — bounds the open-mic false-trigger window     |
| `playback`  | duck/resume (the facet `ListenWindow` already owned)         |
| `pending`   | the BBC example — what was asked, what answers count          |
| `last_turn` | "is the second the same as the first?" → coalesce vs run      |

## The reflex mirror (satellite, Python)

No semantic state — just the scalars needed to react in real time. Pushed down
one-way; never the source of truth.

```python
active_epoch: int            # drop any /play-canned or /speak whose epoch < this
expecting_followup: bool     # re-arm capture WITHOUT wake until the deadline
followup_deadline_ns: int
current_playback: Handle     # kill on supersede (generalize today's _chime_process)
```

## The unified decision logic (the payoff)

A captured utterance arrives carrying its `epoch`:

```
  phase == AwaitingFollowUp && now < deadline:               [Change 2]
      try resolve against pending.{kind, candidates}
        ├─ resolves  → new turn, SAME session, epoch++         (family's feature ✓)
        └─ doesn't   → DISCARD silently                         (kitchen cross-talk ✓)

  wake-initiated (new session):                               [Change 1]
      last_turn == {same utterance, outcome: Resolving}?
        ├─ yes → COALESCE (don't kill the good in-flight answer)  (echo-livelock ✓)
        └─ no  → new session, epoch++, supersede old              (barge-in override ✓)

  any play/response with epoch < active_epoch:                [Change 1]
      → dropped at the satellite                                 (overlap bug ✓)
```

## Lifecycle

```
  Idle
   │ wake → new Session(id, epoch)
   ▼
  Active{turn_id}  (capture → ASR → resolve against pending if any)
   │
   ├─ definite result      → speak → close (or brief grace) → Idle
   ├─ needs clarification   → set pending + deadline, speak question
   │      → AwaitingFollowUp  (push expecting_followup=true down)
   │           │ reply resolves in context → new Active, SAME session, epoch++
   │           │ silence / deadline         → disengage (policy) → Idle
   │           │ wake                        → supersede: new session (override)
   │           │ unresolvable utterance      → discard, stay in AwaitingFollowUp
   └─ user stop/pause       → playback = UserStopped → Idle
```

## First-cut decisions (recorded 2026-06-16)

- **Epoch granularity: per turn** — needed so a mid-session barge-in supersedes a
  follow-up.
- **Bounded session: original turn + at most one follow-up** (`rounds_used` ≤ 1).
  The session spans both turns; it cannot grow past one. General multi-turn is out.
- **Single-slot `Mutex<Conversation>`** — one shared device, one conversation.
- **`Conversation` subsumes `ListenWindow`** (not a wrapper) — one lock domain.
- **Satellite mirrors `epoch` only** — all semantics stay orchestrator-side.

## Open decisions (deferred to the per-change design steps)

- Queue hygiene (Change 1): hard flush vs short cooldown vs both.
- Disengagement on `deadline` (Change 2): silent / soft "okay" / chime.
- Trigger surface (Change 2): only-after-failure (first cut) vs after-every-turn.
- Ack-on-supersede (Change 2): so a barged-over user knows they were heard.
- Resolve-in-context strictness (Change 2): only `candidates` vs picker-with-prior.
- Coalesce equivalence (Change 1): exact vs normalized/fuzzy transcript match.

## How the struct maps to the changes

```
                       Change 1 lands              Change 2 activates
  id ────────────────── ✓ (override/dedup)
  epoch ─────────────── ✓ (playback gate)
  phase ─────────────── ✓ {Idle, Active}          → adds AwaitingFollowUp
  playback ──────────── ✓ (absorbed ListenWindow)
  chime_ducked ──────── ✓ (absorbed)
  last_turn ─────────── ✓ (coalesce guard)
  pending ───────────── present, always None      → populated by SkillOutcome.follow_up
  deadline ──────────── present, unused           → set when pending opens
  Clarification.skill ─ (carried)                 → consumed as picker prior in Change 3
```

Observability note: `session_id` + `epoch` join `turn_id` on every span, which gives
per-conversation traces for free — something `latency-observability` would want.
