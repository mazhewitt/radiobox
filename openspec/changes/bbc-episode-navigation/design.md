## Context

See proposal.md — Why. Facts that shape the approach (verified 2026-09-11):

- Tier 1 plays `items[0]` of the feed (`resolver/src/tiers/tier1Rss.ts`);
  each item carries `<guid>urn:bbc:podcast:<pid>`, title, `itunes:subtitle`,
  `pubDate`, `itunes:duration`. There are no episode numbers anywhere in BBC
  metadata, so "episode 3" is meaningless and out of scope.
- The resolver already observes mpv `playback-time`, `duration`,
  `eof-reached` (`resolver/src/mpvEvents.ts`) — everything "heard" and
  "position" need. The orchestrator only hears about pauses.
- `PlaybackState` (`resolver/src/playback.ts`) has `title`, `mediaTime`,
  `duration`, `source`, `stationId`; no programme or episode identity for
  on-demand.
- `POST /play/chosen` and `POST /resolve/chosen` are byte-identical route
  bodies with `additionalProperties: false` schemas; the orchestrator echoes
  the whole candidate, so any new field must be accepted by the resolver
  before the orchestrator sends it (`playRoute.ts:121-141`, `phonetic`
  comment).
- The orchestrator already holds `ServerState.last_bbc { kind,
  station_or_title, position_s }` refreshed on every pause/duck
  (`http/listening.rs:135`) and consumed by the provider-named-resume cold
  path (`playback_ops/resume.rs:152`), which re-resolves by *title* and seeks.
  `provider-named-resume` pins this field ("position cursor", "SHALL NOT be
  persisted").
- Follow-up machinery: `ClarificationKind::PickFrom` with one candidate is the
  shipped "Did you mean More or Less?" question; `FollowUpAction::{Stop,
  Dismiss, RunAnswer, RunCommand, Discard}`; the pre-check dismissal list
  (`follow_up.rs:143`) contains `"no"`, so today a spoken "no" closes the
  window and runs nothing.
- The resolver's other persisted state uses host-bind-mounted files
  (`Volume=/var/lib/radiobox/catalog-snapshot.json:/app/catalog-snapshot.json:Z`)
  created by an Ansible `file` task. A `radiobox-zone-state.volume` unit is
  installed but **no container mounts it** — `zone.ts` writes
  `/data/zone-state/zone.json` into the container's ephemeral filesystem. Not
  fixed here; noted for `.scratch/`.
- Decisions D1–D13 in `.scratch/bbc-episode-navigation/README.md` are all
  taken; this document records how they map to code, not whether.

## Goals / Non-Goals

**Goals:**

- One owner of episode memory (the resolver), one pure decision function in
  the orchestrator, no new `*Internal` setter in the resolver's playback knot.
- Zero behaviour change for a programme the user keeps up with (newest
  unheard → plays from the start exactly as today, one extra resolver
  round-trip).
- Never a "continue where you left off?" question, in any path.

**Non-Goals:**

- Stepping, dates, topic picks (issues 02/03) — but the listing endpoint and
  play-by-pid are built so 02/03 add no resolver surface.
- Tier 3 heard-awareness. Tier 3 items still get a `PlaybackState`
  `episode_pid` when the brand→episode step knows it, so memory accrues, but
  no listing and no question.
- Cross-device or cross-install sync of episode memory.
- Fixing the unmounted zone-state volume.

## Decisions

1. **Resolver owns episode memory; orchestrator cursor deleted (D5).**
   Alternative: keep `last_bbc.position_s` and add the resolver store beside
   it. Rejected — two memories of "where was I" on either side of an HTTP
   boundary, keyed differently, one persisted and one not (architecture-debt
   06). The cold resume path becomes: `POST /play/chosen { …, episode_pid }`
   then seek to the listing's / state's `resume_from_s`. `last_bbc` keeps
   `kind` and gains `episode_pid: Option<String>` for on-demand (title stays
   for the spoken "Resuming <title>").

2. **Memory file: `episode-memory.json`, host-bind-mounted like the catalog
   snapshot.** Path from `RADIOBOX_EPISODE_MEMORY_PATH` (default
   `/app/episode-memory.json` in-container; tests point it at a tempdir).
   Shape: `{ "<episode_pid>": { programme_id, last_position_s, max_position_s, eof,
   duration_s, last_played_at } }`. Written on `eof-reached`, on pause, on
   stop, and on the next `/play*` (whichever first); written **in place** — not temp + rename: the path is a single-file bind
   mount bound to the inode, and a rename silently detaches the container's
   view from the host file (found on the first VM deploy: the host file stayed
   `{}` across a restart; the catalog snapshot documents the same trap); `warn` on failure; never on the request path's critical section.
   Alternatives: mount the existing zone-state volume (it is not mounted
   anywhere, and fixing that is a separate finding); a new `.volume` unit
   (structural — forces `test-from-scratch-deployment`). The bind-mount file
   pattern is value-level in the existing role → `update.yml` applies it.

3. **Derivations are pure functions with the thresholds as parameters.**
   `heard = eof || max_position_s >= 0.9 * duration_s` (D8);
   `resume_from_s = last_position_s if last_position_s >= 120 else null` (D9);
   `edition_of(anchor, item) = same pid prefix (m0 / w3ct / p0 / b0 …) &&
   |duration − anchor.duration| ≤ max(120 s, 25 % of anchor)` (D10). The
   memory module takes the observed state as a parameter and never imports
   `playback.js` (architecture-debt 07 rule).

4. **Listing endpoint reuses the Tier 1 fetch/parse path and caches
   briefly.** `GET /programmes/:programme_id/episodes?edition_of=<pid>` →
   `{ programme_id, episodes: [...] }`, newest-first by `pubDate`, cap 50,
   memory flags joined per item. A 60 s in-memory cache per programme id hides
   the ~700 ms feed fetch on the "play X" fast path (feeds are `max-age=300`
   upstream). Unknown programme / no feed → 404 `unknown_entity`; feed errors
   → the existing `upstream_bad` mapping. Tier-1-only: a programme id that is
   not in the RSS catalog returns 404 rather than falling to Tier 3.

5. **The heard-aware branch is a decision table in the orchestrator, pure.**
   Critic-driven additions (2026-09-12): a channel that cannot open a window
   (MCP, `/say`, a used-up follow-up round) plays the latest and *says* "You've
   already listened to the latest episode, playing it anyway" — never a silent
   replay, and not a refusal (unlike the `Ambiguous` verdict, there is a
   correct thing to play); a failed edition-filtered listing takes the same
   announced path; a failed seek drops the "from N minutes in" suffix rather
   than claiming a resume that did not happen.
   `fn decide_episode_play(listing, cap_reached) -> PlayLatest{from} |
   Ask{candidate, latest} | PlayLatestAnnounced{from}` in `skills/bbc.rs`
   (small local instance of the architecture-debt 05 pattern). It runs only
   for Tier 1 picks (`DeterministicClear` on a `source: tier1` candidate, or a
   ranked pick whose winner is tier 1); any listing failure → play as today
   (fail open, `warn` span). Regression pin: a newer episode exists and an
   older one is part-heard → play the newer one, no mention of the older.

6. **"No" plays the latest: dismissal fallback on the clarification.**
   `Clarification` gains `on_dismiss: Option<DismissFallback>` (here
   `PlayCandidate(latest)`); the executor's dismissal pre-check consults it
   before `FollowUpAction::Dismiss`. Alternatives: strip `"no"` from the
   dismissal list globally (changes every other window), or a new
   `ClarificationKind::YesNo` (the answer space is still one candidate, so
   `PickFrom` fits; the *kind* is not what changed, the *dismissal outcome*
   is). Silence stays silent (D6, matches the confirm-the-guess window).

7. **Resume = existing seek mechanics after first-playing.** `POST /seek {
   position_s }` absolute, the same call `restart` makes with 0; the
   confirmation is spoken concurrently and says "from N minutes in" (minutes
   rounded down; "from 1 hour 5 minutes in" ≥ 60 min). No new resolver
   concept: the orchestrator reads `resume_from_s` off the listing (or `/state`
   for the cold-resume path) and issues the seek.

8. **`/resolve/chosen` and `/play/chosen` share one handler (debt 08 §4).**
   Adding `episode_pid` to two byte-identical schemas is the moment to fold
   them; request handling of each route is unchanged. One additive response
   change: `/resolve/chosen` now also returns `episode_pid` (spec updated).
   Found in implementation: a definitive `unknown_entity` from the Tier 1 leg
   used to be collapsed into `tier_exhausted` (422) by the cascade's catch-all;
   it now propagates as the 404 the spec requires (critic finding, fixed with
   an end-to-end test through the real cascade).

## Risks / Trade-offs

- [Mixed deploy: orchestrator sends `episode_pid` to an old resolver] →
  found during task 2.3: Fastify's validator runs with `removeAdditional`, so
  unknown fields are stripped, not rejected — the old resolver plays the
  newest episode. The "400 on every ranked turn" comment in the shipped route
  files was wrong. Resolver still deploys first; the orchestrator only sends
  `episode_pid` when non-empty.
- [Extra feed fetch on every Tier 1 play adds latency] → 60 s listing cache;
  measure the "play X" turn on the VM before/after; fail open on timeout (2 s)
  so the worst case is today's behaviour.
- [`playback-time` observer fires every ~1 s; naive write-through would hammer
  the disk] → memory updates in RAM on each tick, file write only on the four
  events in decision 2. Accepted extra: the "next play" hook sits at the top of
  the spawn body, so a watchdog respawn or zone reroute of the *same* item also
  writes (an idempotent ~150 B rewrite) — harmless, noted by the critic.
- [Edition heuristic mis-classifies a one-off long episode] → the filter is
  only applied to the *offer*; a wrong guess yields a different unheard
  episode, never a replay. Thresholds are constants in one place.
- [Heard threshold fires on a stop at 91 % the user meant to finish later] →
  accepted (D8); the "yes" candidate is still available, and the user can say
  "no" to play the latest.
- [Memory file grows without bound] → prune entries older than 180 days on
  write; ~150 B per entry, so even 10 k entries is 1.5 MB.
- [Unmounted zone-state volume discovered en route] → out of scope; file
  under `.scratch/` in task 6.3.

## Migration Plan

1. Deploy resolver (`make deploy-vm`, then prod) — new endpoint and accepted
   fields are backwards-compatible with the old orchestrator.
2. Deploy orchestrator.
3. Rollback: revert orchestrator first (resolver's additions are inert), then
   resolver. The memory file is harmless to leave behind.

## Open Questions

None that change specs or tasks. Deferrable: whether Tier 3 brand playback
should eventually populate `episode_pid` from `brandEpisode.ts` (it can, and
tasks include it as best-effort, but nothing reads it yet).
