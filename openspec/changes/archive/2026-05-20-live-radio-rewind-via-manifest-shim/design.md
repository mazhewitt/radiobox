## Context

Today, when a user says "restart the programme" while listening to BBC live radio mid-show, the orchestrator's schedule-aware-rewind path looks up the programme start, computes Δ, and POSTs `{position_s: Δ, mode: "relative_back_from_live"}` to the resolver. The resolver pre-checks `demuxer-cache-time`, finds ~30 s of buffer, and returns `seek_out_of_buffer`. The user hears "can't rewind that far on live radio" — every time. BBC's web player rewinds the same broadcast freely through ~6 hours of history.

A 2026-05-20 spike (5 variants, two mpv versions, two container Debian suites) traced the failure end-to-end:

1. The master `.m3u8` we resolve to (`a.files.bbci.co.uk/.../bbc_radio_fourfm.m3u8`) points at a *variant* playlist whose URL contains `.norewind.` — that variant carries only 5 segments (~30 s).
2. A sibling `.rewind.m3u8` variant exists at the same Akamai pool, carries 3375 segments (~6 h of audio), and is unauthenticated. So is `.dvr.m3u8` and `.timeshift.m3u8` (all aliases).
3. Pointing mpv directly at `.rewind.m3u8` *still* doesn't give us deep seek. ffmpeg's HLS demuxer treats it as forward-only live because the manifest lacks `#EXT-X-PLAYLIST-TYPE:VOD` / `#EXT-X-ENDLIST`. No mpv flag (`--force-seekable`, `--demuxer-seekable-cache`, `--demuxer-max-back-bytes=512M`) and no ffmpeg HLS option (`live_start_index=-9999`) unlocks the history. mpv 0.40 behaves identically to mpv 0.35.1.
4. Adding `#EXT-X-PLAYLIST-TYPE:EVENT` alone exposes only a ~20-minute window (ffmpeg-internal limitation).
5. Rewriting as `#EXT-X-PLAYLIST-TYPE:VOD` + `#EXT-X-ENDLIST` makes mpv treat the manifest as a complete 6-hour file. A `seek -3000 relative` from time-pos 21 successfully landed at the start of the manifest (~6 h ago) and mpv fetched the historical segments from Akamai on demand.

The fix is therefore a resolver-side **manifest-rewrite shim**: the resolver fetches BBC's `.rewind.m3u8`, transforms it into a VOD-shaped manifest, and serves it locally to mpv. The transform also rewrites relative segment URIs to absolute Akamai URLs so segment fetches go direct (the shim never proxies bytes — only the manifest itself).

This sidesteps mpv entirely. No version bump, no Containerfile change, no streamlink dependency.

The hidden cost: a VOD manifest is by definition frozen ("`EXT-X-ENDLIST` means the playlist is complete"). The snapshot we serve at tune-in carries the live edge as of that moment; the wall clock moves on but the snapshot's stale-live-edge stays fixed. Without intervention, a session left running for an hour will fall off the snapshot's end and mpv will EOF. We address this with periodic seamless reopening (D4 below).

Relevant code: [resolver/src/playback.ts](resolver/src/playback.ts) (mpv invocation, seek pre-check at line ~1462, watchdog logic), [resolver/src/playRoute.ts](resolver/src/playRoute.ts) (HTTP surface), and the orchestrator's playback-control restart routing in [crates/radiobox-orchestrator/src/](crates/radiobox-orchestrator/src/).

## Goals / Non-Goals

**Goals:**

- Restore-the-programme actually rewinds, for any programme whose start is within BBC's ~6 h rewind window.
- "Back to live" / "go live" / "live" voice utterance jumps to the current live edge of a fresh snapshot.
- A session that's been idle/playing for hours doesn't silently die at the snapshot's stale edge — the resolver transparently reopens with a fresh manifest before EOF.
- Seek pre-check stops lying: replace `demuxer-cache-time` with `demuxer-cache-state.seekable-ranges`.
- The whole feature is owned by the resolver and orchestrator; no Pi-side changes, no satellite-side changes.

**Non-Goals:**

- mpv upgrade (proven unnecessary by the spike).
- streamlink, GStreamer, or any new media runtime.
- Rewinding beyond BBC's ~6 h window. For deep historical content, the AOD ("Listen Again") path via podcasts/episodes already exists and is the right product.
- Spotify rewind (out of scope; Spotify has its own seek primitives unchanged by this work).
- Multi-station simultaneous playback (existing single-stream constraint preserved).
- "Resume where you left off" persistence across stops (existing semantics: stop returns to live edge on next play).

## Decisions

### D1 — VOD + ENDLIST is the manifest shape

The shim transforms BBC's `.rewind.m3u8` by injecting `#EXT-X-PLAYLIST-TYPE:VOD` after `#EXTM3U` and appending `#EXT-X-ENDLIST` at the end. Segment URIs are rewritten from relative (`bbc_radio_fourfm-audio=320000-278014254.ts`) to absolute (`https://as-hls-uk-live.akamaized.net/.../bbc_radio_fourfm-audio=320000-278014254.ts`) so mpv fetches them direct from Akamai without needing a segment proxy.

**Rationale**: the 2026-05-20 spike empirically tested 5 manifest variants. Only VOD+ENDLIST gave mpv the full 6 h as seekable. EVENT alone clamps to ~20 min. EVENT + MEDIA-SEQUENCE=0 (which I expected to help) clamps identically. Neither force-seekable nor live_start_index move the needle. The behaviour replicates across mpv 0.35.1 (Debian bookworm, deployed) and mpv 0.40.0 (Debian trixie).

**Alternatives rejected**:
- Upgrade mpv: doesn't help (verified empirically).
- streamlink as downloader-pipe-to-mpv: forward-only pipe, no seek.
- streamlink local HTTP proxy: streamlink doesn't natively rewrite HLS as VOD.
- GStreamer with a different HLS demuxer: too much surface area for a 30-line fix.
- Just serve the .rewind variant directly: same ffmpeg quirk; no seek.

### D2 — The shim lives in the resolver, not a sidecar

A new route on the existing Node resolver: `GET /live-shim/:station_id.m3u8`. The resolver already runs Fastify on `:3000` inside the gluetun network namespace (UK egress) — adding one route costs nothing in deployment surface.

**Rationale**: the resolver already holds the BBC URL pool, the UK egress, and the playback machinery. A separate container/sidecar would duplicate networking config for one HTTP route.

**Alternatives rejected**:
- Standalone Node sidecar: extra Quadlet unit for ~30 lines of code.
- Rust crate in the orchestrator: would force the UK-egress-only request to take a hop, and the orchestrator runs on the Mac Studio (no UK VPN by design).

### D3 — Variant URL derivation: master m3u8 → swap `.norewind` → `.rewind`

The shim's manifest-fetch logic:

1. Read the resolver's existing Tier-2 station URL (the master m3u8: `…/bbc_radio_fourfm.m3u8`).
2. Fetch it once on shim startup (or first request per station).
3. Parse the variant URL it points to (single `BANDWIDTH=…` line containing `.norewind.m3u8`).
4. Construct the rewind variant URL by replacing `.norewind.` with `.rewind.`.
5. Fetch that variant for the manifest rewrite.

Cache the variant URL per station for the resolver's lifetime — the master m3u8 changes infrequently (the UUID in the path is fixed per station). Refresh if the variant fetch ever 404s.

**Rationale**: BBC's master m3u8 is what our Tier 2 catalog points at; we don't want to bypass the catalog logic. The variant URL pattern is the only thing the shim "knows" about BBC's URL structure.

**Alternatives rejected**:
- Hardcode the rewind variant URL pattern in the catalog: tighter coupling, fragile if BBC changes the URL format.
- Derive variant URL from the station_id alone: same fragility.

### D4 — Auto-reopen near snapshot EOF

The resolver subscribes to mpv property changes for `time-pos` and `duration` (already observed for the existing watchdog). When `(duration - time-pos) < REOPEN_THRESHOLD_S` (initial value: **45 seconds**, tunable), the resolver:

1. Records the station_id and the current "live-relative offset" `(duration - time-pos)` — call it `live_offset_s`. Typically near 0 if the user is at live edge.
2. Fetches a fresh shim manifest (new snapshot, new live edge).
3. Calculates the seek target in the new snapshot: `new_duration - live_offset_s`.
4. Reopens mpv on the new shim URL with `--start=<target>` (or equivalent IPC).
5. The audible gap covers only the mpv kill-and-respawn time (same envelope as the existing watchdog respawn, per the live-radio "stalled stream resumes audibly after watchdog respawn" requirement).

If the user is mid-rewind (i.e. `live_offset_s > REOPEN_THRESHOLD_S`), do NOT trigger auto-reopen — the snapshot has plenty of forward headroom. The trigger is only the *forward edge* approaching EOF.

**Rationale**: a VOD snapshot is fundamentally bounded. The only choices are "reopen seamlessly" or "let it die." We pick reopen. The 45-second threshold gives plenty of slack: by the time `(duration - time-pos)` hits 45s, the new snapshot's manifest has had ~5h 59m to accumulate fresh segments at the live edge. Any reopen target the user could possibly seek to is within the new snapshot's seekable range.

**Alternatives rejected**:
- Use EVENT type with periodic manifest refresh: spike proved EVENT doesn't expose the full history.
- Pre-fetch a longer manifest at tune-in: BBC serves a fixed 6 h window; we can't ask for more.
- Just tell the user "this radio stream has expired" after 6 h: bad UX regression.

### D5 — "Return to live" is a forced re-resolve, not a seek

A new `PlaybackAction::BackToLive` joins the existing playback verbs in the orchestrator. When `current_provider == Bbc` and the resolver's state reports `kind == "live"`:

1. Orchestrator POSTs `{ "mode": "live_edge" }` to the resolver's `/seek` endpoint.
2. Resolver triggers the same auto-reopen machinery (D4) on demand: fetch fresh shim manifest, reopen mpv at the new snapshot's live edge.
3. Confirmation: "back to live" (or programme-aware: "back to live, $programme_title").

If the user wasn't listening to live radio (Spotify, AOD, idle), the orchestrator returns a graceful-refusal envelope ("nothing to catch up to").

**Rationale**: from the user's perspective, "back to live" is the inverse of "restart the programme" — same machinery, same audible gap, semantically just "tell me what's happening right now". Implementing it as a force-reopen reuses D4's code path; no separate "seek to seekable-end" logic.

**Alternatives rejected**:
- Treat it as a normal seek to `duration`: works for the current snapshot but the snapshot's live edge may be several minutes behind wall-clock by the time the user issues the command. Reopening gets us the actual current live edge.

### D6 — Replace the seek pre-check property

The existing pre-check at [resolver/src/playback.ts](resolver/src/playback.ts) line ~1462 reads `demuxer-cache-time`, which has been the source of `rewind_out_of_buffer` false negatives. Replace with:

```
const cacheState = await ipc.getProperty('demuxer-cache-state')
const seekableRanges = cacheState?.['seekable-ranges'] ?? []
const earliestSeekable = Math.min(...seekableRanges.map(r => r.start))
if (now_pos - target_pos > now_pos - earliestSeekable) {
  return { ok: false, error: { kind: 'seek_out_of_buffer', buffered_s: now_pos - earliestSeekable } }
}
```

With the VOD shim, `seekable-ranges[0].start` is reliably `~0` and the pre-check passes for any rewind ≤ 6 h. With non-shimmed playback (AOD episodes, etc.), `seekable-ranges` still reflects mpv's honest view — the pre-check stays correct in both paths.

### D7 — Watchdog distinguishes stale-edge EOF from real failure

The existing watchdog at [resolver/src/playback.ts](resolver/src/playback.ts) treats `eof-reached: true` during a playing state as an error. With the shim, a session approaching the stale live edge generates a benign EOF that the watchdog must NOT escalate.

The auto-reopen (D4) fires *before* EOF (at 45s remaining), so under normal conditions the watchdog never sees a stale-edge EOF. But if the auto-reopen itself fails (network blip during the new-shim fetch), the EOF *does* reach the watchdog. The watchdog SHALL:

- If `kind == "live"` AND `(duration - time-pos) < REOPEN_THRESHOLD_S` at the moment of EOF → treat as "auto-reopen missed", retry the reopen once.
- Else (EOF in middle of file, or auto-reopen retry also failed) → existing `playback_stalled_repeatedly` error path.

### D8 — Station coverage check is a one-off pre-flight

Before merging, run a small Node script against every station in the resolver's BBC catalog: fetch the master m3u8, confirm the variant URL contains `.norewind.`, swap to `.rewind.` and confirm the rewrite returns a 200 with >100 segments. Stations where the swap fails fall back to current behaviour (direct master URL, no rewind support) and the catalog is annotated so the orchestrator surfaces `rewind_out_of_buffer` for them.

**Rationale**: we've only proven the `.norewind` → `.rewind` swap on Radio 4. The spike has high confidence it generalises (the same Akamai pool serves all BBC live HLS), but a 2-minute pre-flight check is cheaper than discovering a regression in prod.

### D9 — Two-mode shim: live URL for forward-play, shim URL for rewind only

**Discovered during UTM validation, 2026-05-20**: a VOD-shaped frozen snapshot (`#EXT-X-ENDLIST`) cannot serve as the manifest for forward-only live playback. mpv started at the snapshot's live edge has no forward content to play (snapshot is frozen at fetch time), hits EOF immediately, the proactive reopen fires, new snapshot lands at the same situation → loop. Starting back from the edge gives some forward room but produces a steady drip of ~1.5s audible gaps every snapshot-headroom-period (~3 min at `--start=99%`).

The shim is therefore split into two modes:

1. **Forward-play / live**: the resolver's Tier 2 dispatch returns BBC's master `.m3u8` URL (today's behaviour, no shim, no ENDLIST, normal HLS sliding-window live). mpv plays forever forward with no EOF.
2. **Rewind**: when the user requests a backward seek (`POST /seek` with `mode: "relative_back_from_live"`), the resolver kills mpv, fetches a fresh shim manifest (`/live-shim/<station>.m3u8` — VOD-shaped, full 6h seekable), restarts mpv on the shim URL, and issues the seek. Subsequent rewinds (still inside the snapshot) are pure mpv IPC seeks — no respawn.
3. **Back to live**: `POST /seek` with `mode: "live_edge"` — if mpv is currently on the shim URL, the resolver kills mpv and restarts on the master live URL. If already on master, it's a no-op (apart from confirming).

**Audible-gap mitigation**: the mode swap involves an mpv kill+respawn (~1.5s gap). The orchestrator covers this by speaking a Piper TTS confirmation ("returning to live" / "restarting the programme") in parallel with the POST. The TTS plays during the gap, masking the silence.

**Rationale**: live listening — the dominant use case — gains nothing from the shim. It only needs the historically-tested live HLS path. The shim's purpose is rewind, full stop. Two modes, each fit for its job.

**Implications for prior decisions**:
- D4 (auto-reopen near EOF) now applies only when mpv is on the shim URL (rewound). Master-URL playback has natural sliding-window behaviour and never hits EOF.
- D5 (back-to-live as force re-resolve) is replaced by the mode swap above: kill+respawn on the master URL.
- D6 (seekable-ranges pre-check) stays correct — the pre-check now only fires after the URL swap, when mpv is on the shim.

**Alternatives rejected**:
- Single-URL shim with `--start=99%`: ~17 audible gaps per hour of live listening; unacceptable for talk radio.
- Adaptive shim (no ENDLIST until first rewind, then ENDLIST + VOD): elegant but untested; would require a second spike. Could revisit if the two-mode UX proves fragile.

## Risks / Trade-offs

- **[Risk] The "stale snapshot" problem worsens for very long unattended sessions.** Mitigation: D4 auto-reopens before EOF, transparent to the user. Worst case: an unattended session that loses VPN during the reopen window sees a brief audible gap until VPN recovers — same risk envelope as the existing watchdog respawn.

- **[Risk] mpv's `--start=<target>` semantics for absolute timestamps in VOD playlists may differ from what the spike measured (the spike used relative seeks).** Mitigation: cover in implementation with an integration test that opens mpv on a shim URL with a known `--start` and verifies `time-pos` lands within ±1s. If `--start` is unreliable, fall back to `--start=0` + IPC `seek <target> absolute` immediately after spawn (one extra IPC roundtrip, harmless).

- **[Risk] BBC could remove `.rewind.` variant from a station, or change the URL pattern.** Mitigation: D8 pre-flight at deploy time + catch the 404 at runtime and fall back to direct-master playback (current behaviour, no rewind, but the stream still plays). User-visible only as "can't rewind that far on live radio" on rewind attempts — same failure mode as today.

- **[Risk] The shim becomes a hot path that fetches BBC manifests on every reopen.** A long session reopens every ~5h 59m (since auto-reopen fires at 45s from EOF on a 6h snapshot). The fetch is one HTTP GET, ~300 KB, against Akamai — negligible. Multiple concurrent listeners are not a use case (single-household single-stream constraint).

- **[Risk] The injected `EXT-X-ENDLIST` is technically incorrect — the BBC playlist is *not* complete.** Mitigation: it's a lie we tell mpv to get the desired behaviour. The shim is not a public-facing HLS endpoint; only the local mpv consumes it. The lie produces no observable bug because the auto-reopen replaces the manifest before EOF would matter.

- **[Trade-off] Seek pre-check property change is intentionally cross-cutting** (affects both live and AOD playback) but generic — replacing `demuxer-cache-time` with `seekable-ranges` is a strict improvement in both cases.

- **[Trade-off] Single-step variant derivation (master → variant URL string swap) is brittle if BBC changes URL format.** A more robust design would parse-then-construct from station-id alone. Picking string-swap because (a) the URL format has been stable for years and (b) string-swap is one line. If BBC churns, D3 is the single function to update.
