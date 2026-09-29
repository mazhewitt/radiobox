> **DRAFT: ADR 0001 accepted 2026-09-29** (`docs/adr/0001-resolver-playback-lifecycle-scopes.md`). This is step 2 of the `architecture-debt-survey/07` programme. Do not apply it until step 1 (the fake-mpv test harness plus public-surface characterisation tests) has landed. Its open questions were decided by Maz on 2026-09-29 (rows F–I).

## Why

The resolver replaces its mpv process on several paths: the watchdog respawn, a booked backoff respawn, the live-shim swaps, seek swaps, and the zone reroute. Each of these starts the new mpv **playing, at full volume, as a fresh attempt**, whatever the old one was doing. Reading the code for ADR 0001 turned up a family of bugs where that default is wrong: a wake's pause, a chime's duck, or the resolver's own kill get lost across a replacement.

The principle (Maz, 2026-09-29) is to fix open behavioural bugs and record the desired behaviour as tests at the public surface **before** the lifecycle refactor. The refactor units can then use "behaviour tests unchanged" as their pass criterion. These fixes are minimal and land on the current shape. New module-level state is acceptable here; the refactor moves it later.

Sources:

- `.scratch/bbc-live-stall-recovery/04-wake-during-booked-respawn.md`
- `.scratch/architecture-debt-survey/07-resolver-playback-distributed-god-object.md`, section "2026-09-29 — unit 0.5 placements scout" (findings c1, c2, the duck side finding, the Spawn-exit note, and the three replacement markers)

## What Changes

**Every row starts as a red test at the public surface:** HTTP routes or the Player's public functions, driven against the step-1 fake mpv, with no `__*ForTests` seam. Only then does it get a minimal fix. **If a row will not go red, its finding was wrong:** record that under the row in this file, and drop the row and any delta scenario that belongs to it. **If a row's minimal fix would be a tangle on the current code** (it needs new state threaded through several knot modules, a new `__*ForTests` seam, or a `playback.js` importer the ratchet would reject), it moves out of this change to the refactor unit that gives its state a home (ADR 0001, "Why this path" → Order); record the move under the row and take its delta scenarios with it. Rows E and F are the likeliest. **A guard is the one exception to the drop rule:** it pins decided behaviour that is already true today but that another row's fix would break (row F's user-seek half, row I). A guard is written before that fix and must stay green through it. The orchestrator rows (G's guard, H's orchestrator half) use the orchestrator's own public surface: the skill or `playback_ops` function under test, against a wiremock resolver.

- **A. A `/pause` during a booked backoff respawn is honoured** (`bbc-live-stall-recovery/04`). Today:
  - `pausePlaybackBody` acts only from `playing` (`resolver/src/pauseResume.ts:32`). While a respawn is booked, the state is `loading`, and if the old mpv has already exited the pause returns `idle` (`:28-30`).
  - The booked respawn then fires (`watchdogRespawn.ts:180-183`) and plays unpaused under the voice turn.
  - The orchestrator sends `/unpause` at the end of the listen window from its own `ListenDucked` intent (`crates/radiobox-orchestrator/src/conversation.rs:425-430`), not from the resolver's answer. So a pause the resolver has recorded must be resumable from that `/unpause`. The `paused` flag returned to the satellite (`http/listening.rs`, `paused = envelope.state == "paused"`) is truthful only if `/pause` reports `paused`.
  - Desired: `/pause` reports `paused`, no audio starts while paused, and `/unpause` resumes the same content. The implementation choice between 04's options (cancel the booking and respawn on unpause, or spawn with `--pause`) is left to the fix.
- **B. A terminal event while paused inside an open stall episode does not restart audio** (finding c1, unreproduced).
  - Today: an mpv exit, `idle-active=true` or `eof-reached` while paused (`spawnPlayback.ts:157-159`, `mpvEvents.ts:131-133,164,184`) reaches `handleTerminalDuringEpisode`, which books a respawn that plays.
  - The live-radio spec already forbids this ("the watchdog does not evaluate or respawn while paused"). Only the tick path honours it.
- **C. A duck survives a Spawn replacement** (unreproduced).
  - Today: the duck bookkeeping is process-scoped (`volume.ts:17-18`), but `buildMpvArgs` passes no `--volume`. A respawn during a chime therefore brings mpv back at 100 % under the chime.
  - Desired: the replacement starts at the ducked level. The duck bookkeeping stays with `volume.ts`, and `/volume/restore` still ends the duck.
- **D. An intentional kill is not a failed attempt.**
  - Today: the per-child `exit` listener (`spawnPlayback.ts:253`) also fires for the resolver's own kill (`mpvProcess.ts:57` adds a second listener rather than replacing it). Inside an open stall episode, `handleMpvExit` then books a backoff respawn on top of the replacement (the zone-switch residual of 04, and the Known risk in the archived `live-stall-backoff-retry`).
  - Reading also suggests that outside a stall episode the same exit briefly writes `error / playback_exited` into `/state` before `loading`, because the exit fires while the state is still `playing`. The red test should pin down which of these actually happens.
- **E. One Spawn-replacement slot instead of three markers**, but only if the tests show the collisions are real behaviour.
  - The three markers are `watchdogRespawnInFlight` (`watchdogRespawn.ts:34`), `pendingBackoffRespawn` (`:36`) and `liveShimReopenInFlight` (`liveShimReopen.ts:34`).
  - The first two do see each other in `handleTerminalDuringEpisode` (`watchdogRespawn.ts:158,161`). Neither of them sees the live-shim marker, the live-shim paths see neither of them, and the zone reroute has no marker at all.
  - Candidate collisions: a live-shim swap or EOF retry while a backoff respawn is booked, or a zone reroute while one is in flight or booked.
  - No delta until one goes red. The user-facing symptom would be a double replacement: an extra gap, or a booked respawn killing a fresh swap.
- **F. The stall ledger across a stream swap — decided 2026-09-29 (Maz): swaps the resolver makes itself keep the ledger; user seeks reset it.**
  - Today: the ledger is keyed on `url` (`resolver/src/watchdog.ts:133,237`; the booked respawn checks it at `watchdogRespawn.ts:93`). So every stream swap silently ends the stall episode, which resets `consecutive` and the 10-minute ceiling. That includes the swaps the resolver makes on its own, so an outage that keeps flapping across the shim ↔ master boundary never backs off or gives up.
  - Decided: swaps the resolver makes itself keep the open stall episode (backoff step, `consecutive`, 10-minute clock). These are the automatic shim → live swap near the snapshot edge (`liveShimReopen.ts:36-48`, body `:156-202`) and its EOF retry (`mpvEvents.ts:162-181`). A user-initiated `/seek` ("back to live", rewind, "restart the programme") starts a fresh ledger, as a fresh `/play` already does. A zone reroute is not a seek and keeps the ledger (row D already pins `consecutive` unchanged across a zone switch).
  - Fix: replace the URL-keyed rule. A URL change no longer ends the episode (`watchdog.ts:133`, `:237`), and the booked respawn's validity check (`watchdogRespawn.ts:93`) stops comparing `episode.url`; it keeps `currentContentRef !== ref`, and what a booked respawn does across a swap is row E's question. The ledger learns who caused the swap from where the reset happens: the `/seek` body (`seekPlaybackBody`, `seek.ts:42`) resets it on an accepted seek, and `performLiveShimReopen` does not. The reset belongs at the `/seek` entry, not in a swap body, because `shimToMasterInlineBody` is reached only from `/seek` while `performLiveShimReopen` is reached only from the resolver.
  - Red first: the "resolver swap keeps the ledger" half is red today. The "user seek resets it" half is already true today, by the URL rule this fix removes. Write both before the fix. The second is a **guard** that must stay green through it.
  - Scope, taken literally from the decision: every accepted user `/seek` resets the ledger, in-stream seeks with no swap included. If the red tests show that resetting on an in-stream seek of a stalled stream is wrong, that is a new question for Maz, not a silent narrowing.
  - Delta: `live-radio` MODIFIED "Live-radio playback recovers from mid-stream stalls without user intervention" (only the "or the content changes" clause of the scenario "Retrying stops when the content is no longer wanted or playback recovers") and ADDED "A stall episode survives the resolver's own stream swaps and ends at a user seek"; `latency-observability` MODIFIED "Resolver stages" (the same clause in the `attrs.consecutive` reset list).
- **G. A zone reroute keeps a paused stream paused — decided 2026-09-29 (Maz)** (was open question c2, unreproduced).
  - Today: `setZone` (`zone.ts:263`) and `fallbackToKitchen` (`zone.ts:315`) call `reroutePlaybackBody` (`spawnPlayback.ts:121-126`), which respawns playing. That includes the respawn onto the kitchen speaker when the living room drops.
  - Decided: an explicit zone switch and the reachability fallback to the kitchen both respawn paused when the stream was paused. A later `/unpause` resumes on the new zone, with on-demand content at its position. Shares row A's pause-intent state.
  - No orchestrator protocol change, because a voice zone switch still resumes. At wake the orchestrator's intent goes `Playing → ListenDucked` (`crates/radiobox-orchestrator/src/conversation.rs:425-430`). The zone skill (`skills/zone.rs`) never calls `note_provider_playing`, so at the end of the listen window `end_listen_inner` (`conversation.rs:824`; the resume check and unpause at `:853-866`) still owes the resume and sends `/unpause` (`http/listening.rs:229`). Consequence: after a voice zone switch, audio resumes after the spoken reply rather than during it.
  - Required guard: an orchestrator test pinning that a zone-skill dispatch during a listen window leaves the intent `ListenDucked`, so the end of the listen window unpauses. Without it, a later `note_provider_playing` in the zone skill would silently leave every voice zone switch paused.
  - Delta: `speaker-zones` ADDED "A zone reroute keeps a paused stream paused".
- **H. A seek while paused — decided 2026-09-29 (Maz): the resolver keeps pause across every stream swap; a voice seek resumes, and the orchestrator does the resuming.**
  - Today: an in-stream seek is an IPC seek and mpv stays paused (`seek.ts:68,78,134,140,153,175,211`). A swap seek respawns playing: `relative_back_from_live` on master, or `live_edge` / forward past the edge on the shim (`liveShimReopen.ts:66-154`). So does the EOF retry, which can fire while paused (`mpvEvents.ts:164,178`). The automatic swap fires only while playing (`liveShimReopen.ts:39`).
  - Resolver, decided: every stream swap keeps the session's pause state, so a swap seek behaves like an in-stream seek. For a paused session, `/seek` answers once the replacement has loaded paused, not once it reaches `playing`. This qualifies the `playback` `/seek` requirement's "once mpv reaches `playing`" for the paused case. A `/unpause` sent straight after the seek must resume even if the replacement has not finished loading, which is row A's pause intent again.
  - Orchestrator, decided: after a successful BBC seek, the orchestrator's seek paths mark intent Playing (`note_provider_playing`) and send the existing `/unpause`. So "rewind 5 minutes", "back to live" and "restart the programme" always end playing, including after an explicit user pause and for in-stream seeks. The entry points are `playback_ops/seek_relative.rs` (`seek_bbc_on_demand`, `seek_bbc_live_rewind`, `seek_bbc_live_forward`), `playback_ops/back_to_live.rs` (`back_to_live_seek`) and `playback_ops/restart.rs` (the on-demand seek to 0 at `:86` and `restart_bbc_live`). There is no resolver HTTP contract change.
  - Found while recording the decision: the voice adapters already call `note_provider_playing` after most successful seeks (`skills/playback_control/seek.rs:72,84,112` via `:304-309`; `back_to_live.rs:108-111`; `restart.rs:22-65`). That makes `end_listen_inner` skip its `/unpause`. Reading therefore suggests that **today an in-stream voice seek during the listen window ends paused**: the wake paused the resolver, the IPC seek keeps it paused, and nothing unpauses it. `seek.rs` does not call it for `SwappedToLive` / `AtLiveEdge`. The red test confirms or refutes this.
  - Consequences to note:
    - `playback_ops` is shared with the MCP adapter (`http/playback/mod.rs:254,378`). MCP seeks therefore resume too, and once the intent marking sits in `playback_ops`, an MCP seek clears `UserStopped`. The decision names `playback_ops`; this is flagged, not bent.
    - Audio resumes as soon as the seek lands, which can be under the spoken confirmation. The swap seeks already play under it today.
  - Out of scope:
    - The Spotify seek branch (`seek_spotify`) has the same shape: the adapter's `note_provider_playing` makes the end of the listen window skip the Spotify resume. The resolver is not involved. Flagged, not decided.
    - The resume seeks that follow a fresh `/play` (`on_demand.rs:639`, `playback_ops/resume.rs:180`) run on a playing stream.
  - Delta: `playback` ADDED "A stream swap keeps a paused session paused" (resolver) and ADDED "A voice seek ends with playback playing" (orchestrator).
- **I. `error` does not end the Playout, and a seek out of `error` starts a fresh stall ledger — decided 2026-09-29 (Maz).**
  - Today: a seek is still accepted from `error` (`seek.ts:55,87,144` gate only on idle/stopped). After a give-up (`playback_stalled_repeatedly`: the tick at `watchdog.ts:179-189`, the terminal path at `:239-248`) the stall episode lingers until the next `/play` or `/stop`. An expired episode makes the next stall on the same URL give up at once (ceiling `WATCHDOG_RETRY_CEILING_MS`, `watchdog.ts:35`).
    - Only a swap seek respawns the content out of `error`, and every swap seek changes the URL. So today the URL rule already hands a seek out of `error` a fresh ledger, by accident. Row F removes that rule.
  - Decided: the Playout stays open on `error` (ADR 0001, *Playout lifetime*). Leaving `error` via a seek resets the stall-episode ledger, so a retry after the 10-minute give-up gets the full backoff and ceiling again. The `/seek` reset from row F implements both rows.
  - Red first: expected **green** today, because of the URL rule. It is a guard, written before row F's fix and required to stay green through it. The drop rule does not apply to a guard for a decided behaviour that another row's fix would break. It lands with row F.
  - Finding, with no delta and not changed by this decision: an in-stream seek does not leave `error`.
    - After a tick give-up the stalled mpv is left running (`watchdog.ts:331-337` transitions without a kill). The IPC seek reaches it, but nothing moves `/state` out of `error`, because `mpvEvents.ts` leaves only `loading` for `playing`. The watchdog then stops evaluating (`watchdog.ts:131`).
    - After a terminal-path give-up (`watchdogRespawn.ts:166-169`) mpv is gone. An in-stream seek then reports success against no process (`seek.ts:64-69`, `:208-228`), and row H's `/unpause` that follows returns `idle`.
  - Delta: `live-radio` ADDED "A seek out of `error` starts a fresh stall episode".

## Impact

- **Affected specs:**
  - `live-radio`:
    - ADDED "A paused live-radio session stays silent through stall recovery" (rows A, B);
    - ADDED "A resolver-initiated mpv replacement is not a failed recovery attempt" (row D);
    - ADDED "A stall episode survives the resolver's own stream swaps and ends at a user seek" (row F);
    - ADDED "A seek out of `error` starts a fresh stall episode" (row I);
    - MODIFIED "Live-radio playback recovers from mid-stream stalls without user intervention" (row F). This changes only the "or the content changes" clause of the scenario "Retrying stops when the content is no longer wanted or playback recovers".
  - `latency-observability`: MODIFIED "Resolver stages" (row F). This changes only the same clause in the `attrs.consecutive` reset list of the scenario "Respawn span captures watchdog recovery".
  - `audio-duck-on-wake`: ADDED "A duck survives the resolver replacing mpv" (row C).
  - `speaker-zones`: ADDED "A zone reroute keeps a paused stream paused" (row G).
  - `playback`: ADDED "A stream swap keeps a paused session paused" (row H, resolver) and ADDED "A voice seek ends with playback playing" (row H, orchestrator).
  - New behaviour goes in ADDED requirements, so archiving cannot overwrite newer prose in the large stall-recovery, `/seek` and zone requirements. The two MODIFIED requirements are copied in full from `openspec/specs/` as of 2026-09-29, with one clause changed.
  - **After archiving, diff `openspec/specs/` against its pre-archive state.** `openspec archive` replaces a MODIFIED requirement wholesale and checks only scenario names. Any prose that lands on main in "Live-radio playback recovers from mid-stream stalls without user intervention" or "Resolver stages" after this delta was written would be silently deleted; restore it by hand.
  - Row E adds a delta only once it goes red.
- **Affected code:**
  - Resolver: `resolver/src/pauseResume.ts`, `watchdogRespawn.ts`, `spawnPlayback.ts`, `mpvProcess.ts`, `mpvEvents.ts`, `volume.ts`, `mpvArgs.ts`, `watchdog.ts` and `seek.ts` (rows F, I: the URL rule goes, and `/seek` resets the ledger), `liveShimReopen.ts` (row H: swaps keep pause; row E).
  - Orchestrator: `crates/radiobox-orchestrator/src/playback_ops/seek_relative.rs`, `playback_ops/back_to_live.rs` and `playback_ops/restart.rs` (row H). A guard test for row G, in `skills/zone.rs` tests or `conversation_tests.rs`.
  - New resolver state goes into modules that already import `playback.js`.
  - `playbackSeamRatchet.test.ts` pins (24 seams, 16 importers) must not rise.
- **Tiers and targets:**
  - Tier 2 live radio (stall recovery, live-shim swaps, seeks) and Tier 1/2 on-demand (respawns and reroutes resume at position, seeks).
  - Runs in the resolver and orchestrator containers on the Pi (prod) and the Fusion VM (dev). No VPN dependency beyond live radio's existing one.
  - Row H is the only orchestrator behaviour change. It uses the existing `/unpause`, so no resolver HTTP contract changes and the `contracts/resolver/` fixtures are unchanged. The `/state` and `/seek` response shapes are unchanged; only when a paused swap seek answers changes (once loaded paused, not at `playing`).
- **Rollout:** `make test-local`, then `make deploy-vm` + an in-container version check + `make test-all`. After that, a Pi deploy from a clean jj workspace off main, handed to Maz, followed by **about a week of soak** before refactor unit A starts. The Pi deploy ships both the resolver and the orchestrator (`update.yml`). Watch Loki for `resolver.mpv.respawn`, `playback_exited` and `playback_failed_to_start` rates against the week before. By ear, check a voice rewind and a voice zone switch during playback: both must end playing, and the zone switch resumes after its reply.
