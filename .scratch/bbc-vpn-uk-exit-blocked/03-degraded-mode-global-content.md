# Degraded mode: serve globally-available BBC content when the VPN is geo-blocked

Status: ready-for-agent for the follow-on 2 **measurement only** (decided 2026-09-22, Maz); follow-on 1 shipped 2026-09-21 and VM-proved — was: ready-for-human — follow-on 1 (degraded rewind) implemented 2026-09-21, VM WW-base proof + follow-on 2 measurement outstanding — was: ready-for-agent — decided 2026-09-21 (Maz): **follow-on 1 (degraded rewind), ALL THREE PATHS in one change**: thread `feed: LiveFeed` into `buildShimManifest`, key `liveShimCache` on `(stationId, feed)`, and give `masterUrlContentRef` / the auto-swap and watchdog-respawn base a feed-aware URL, so a rewind while `connected:false` fetches the WW `.rewind.m3u8` (verified 200 on 2026-08-06). Unit tests per path (resolution, auto-swap, watchdog respawn) with the WW base, plus a VM run pointing the resolver at the WW base directly (no VPN needed). Follow-on 2 stays gated on a catalog-miss-while-degraded measurement. Previously: ready-for-human (re-triaged 2026-09-20) — **live-radio half implemented, specced, verified end-to-end on the VM (20/20) and deployed to the Pi on 2026-08-08**. Two scoped follow-ons remain: degraded rewind, and catalog-miss on-demand search (much smaller than originally written — see follow-on 2). See "Implemented 2026-08-08" and "Verified end-to-end". Concept, feasibility and behaviour settled by mazda 2026-08-06 — see "Decisions".
Reported: 2026-08-06
Reporter: mazda (proposed as the third option alongside `01`'s provider choices)

## What

Today a geo-blocked VPN means **every** BBC turn fails with a spoken error, even
though a large fraction of the catalogue is reachable from a non-UK IP. Instead
of failing the turn, fall back to what still works.

This is worth more than a consolation prize: the measurements below show live
radio — including Radio 4 — keeps working without any UK IP at all.

## Feasibility: measured, not assumed

Run from the Pi host on the household's own Swiss IP (`212.51.152.67`,
`X-Country: "ch"`), i.e. exactly the "no working VPN" condition:

| Content path | From non-UK IP | Evidence |
|---|---|---|
| **Tier 1 podcasts** (RSS + enclosure) | **works** (network); resolver partly blocks it — see gate 2 below | `podcasts.files.bbci.co.uk/*.rss` → 200; enclosure fetch → 206 |
| **Live radio, WW feed** (`hls/nonuk/…/cfs`, Cloudfront) | **works** | master 200, **real audio segments 200 / 81 592 bytes** for `bbc_radio_fourfm`, `bbc_world_service`, `bbc_radio_two`, `bbc_6music` |
| Live radio, UK feed (`hls/uk/…/aks`, Akamai) | blocked | segments **403** for all four stations |
| Live radio via MediaSelector | mostly blocked | `bbc_world_service` returns media; `bbc_radio_fourfm`, `bbc_radio_two` → `selectionunavailable` |
| **Tier 2 on-demand** (MediaSelector by vpid) | blocked | `selectionunavailable` for every vpid tried |

So degraded mode can offer **all podcasts and all live stations**, and must
refuse **on-demand programmes**. Radio 4 specifically *does* work — the question
in the title of this issue is answered yes.

## The mechanism already exists

Two pieces are already in the code and need wiring, not inventing:

1. **`RADIOBOX_LIVE_HLS_BASE_URL`** (`resolver/src/tiers/tier2MediaSelector.ts:25`)
   already switches the live base between the UK Akamai feed and the WW
   Cloudfront feed. The header comment states the WW feed exists "via the
   `RADIOBOX_LIVE_HLS_BASE_URL` env override for regression testing against the
   international feed" — degraded mode is that switch, chosen at runtime instead
   of at deploy time.
2. **`resolveLiveRadio`** (`tier2MediaSelector.ts:139`) already catches
   `selectionunavailable` and falls back to `deterministicLiveDashUrl(stationId)`.
   With the WW base that fallback resolves to a playable stream — which is
   precisely why Radio 4 works above despite MediaSelector refusing it.

What has to change is the **gate**. There are four VPN gates and they are not
equivalent — checked 2026-08-06, and only the first genuinely needs changing:

| # | Site | Guards | Degraded-mode action |
|---|---|---|---|
| 1 | `cascade.ts:49-64` | live radio: `connected && GB` → tier2, else skip → 422 | **Change.** Not-UK selects the WW base instead of skipping. This is the whole live-radio fix. |
| 2 | `cascade.ts:82` (`resolveAudioBySearch`) | throws 503 before any tier runs | **Consider.** It gates browser search, which genuinely needs the VPN — but it also blocks a tier-1 podcast candidate the search would have found. See below. |
| 3 | `cascade.ts:131` (`resolveAudioByCandidate`) | non-tier1 candidates only | **Leave.** Correctly guards tier3/on-demand, which is unavailable anyway. |
| 4 | `playRoute.ts:222` | `/schedules` only, not `/play` | **Leave.** Unrelated to playback. |

**Podcasts already work with the VPN down — partially.**
`resolveAudioByCandidate` handles `candidate.source === 'tier1'` at lines 98-128
and returns *before* reaching the gate at 131, so a known tier-1 candidate
resolves fine today with no UK IP. What breaks is *finding* one: reaching a
candidate via `audio_search` hits gate 2 and 503s first. So the podcast half of
degraded mode is about candidate discovery (index/catalog lookup) rather than
playback, and how much work it needs depends on how often the box can name a
tier-1 candidate without searching.

Net: live radio is the high-value, low-effort half — gate 1 plus a base-URL
selection. Podcast discovery is the follow-on.

### The known cost — do not skip this

The same header comment warns the WW feed **"silently substitutes
rights-restricted UK content (Radio 1 chart, 5 Live cricket, etc.) rather than
returning an error"**. So in degraded mode a listener can get substitute
programming with no error anywhere. That is tolerable for a deliberate degraded
mode and unacceptable as a silent default — which is why the announcement
decision below is not cosmetic. It also interacts with the never-blind-play /
verdict work (`search-improvements/archive/03-never-blind-play`): the box should
not claim to be playing Radio 4 if the feed may be substituting.

## Relationship to `02`

Softer than a hard dependency, and worth stating precisely so nobody blocks on
the wrong thing:

- The **in-band signal already exists** — `getVpnReadiness()`
  (`resolver/src/vpn.ts:71`) is what `cascade.ts` already calls per request. This
  issue can be built on it today; it does **not** need `02` to land first.
- `02` is the **operator-visibility** half (alerting, periodic emission). It is
  complementary: with degraded mode shipped, a geo-block stops being
  user-visible, which makes `02` *more* important, not less — otherwise the box
  quietly serves the WW feed for weeks and nobody notices the VPN is dead.

Ship them together if possible; if not, `03` first restores service and `02`
stops it becoming invisible.

## Decisions (mazda, 2026-08-06)

**Degrade silently; speak only on refusal.**

1. **No announcement on a successful turn.** Degraded mode engages
   automatically on `connected:false` and says nothing. A "playing Radio 4"
   confirmation stays exactly as it is today.
2. **Silent content substitution is accepted.** The WW feed's rights-restricted
   swapping (see the cost section above) was put to mazda explicitly and
   accepted. Do **not** add per-turn hedging to the confirmation, and do not
   treat this as an open question — it is closed.
3. **Announce degraded mode only when the user asks for something degraded mode
   cannot serve** — in practice, on-demand programmes. The refusal says the box
   is in degraded mode; it does not fire on live-radio or podcast turns.

Default for the one sub-question mazda did not address — **the refusal does not
auto-substitute**. It explains and stops, rather than silently serving a podcast
feed in place of the requested episode. This keeps kind-substitution out of the
degraded path (same trap as `search-improvements/11`) and is a smaller, safer
first cut. Revisit only if the plain refusal proves annoying in use.

## Implemented 2026-08-08 — live-radio half

Shipped: `deterministicLiveDashUrl(stationId, feed)` and
`resolveLiveRadio(..., feed)` in `tier2MediaSelector.ts`; the gate-1 mode switch
in `cascade.ts` (`feed` + `degraded` span attrs); and `AppError::GeoBlocked` in
the orchestrator so an on-demand refusal speaks "the UK connection is down, so I
can only play live radio right now" instead of the generic "cannot reach
playback". Specs updated in `content-resolution`, `content-resolution-service`
and `live-radio`.

The phrase names **live radio and podcasts**, and VM measurement (below)
confirms both are real. A regression test
(`geo_blocked_phrase_names_both_things_degraded_mode_can_still_serve`) pins it.

### Verified end-to-end on the Fusion VM, 2026-08-08 — 20/20

Real containers, UK gate broken by hiding `www.bbc.co.uk` from the resolver.
`make test-all` green first (`MAKE_EXIT=0`).

| Assertion | Evidence |
|---|---|
| Baseline uses the UK feed (no WW leak into the healthy path) | `hls/uk/.../aks` |
| Degraded live radio returns **200, not 422** | `hls/nonuk/.../cfs` |
| The WW URL is really playable | master/variant/segment `200 200 200`, **81 592 B** |
| `play_live_radio` plays while degraded | `state=playing`, `source=tier2` |
| A named podcast still plays | `The Archers` → `source=tier1`, real episode |
| A tier3-only programme refuses | `Pete Tong` → 503 `resolver_unreachable` |
| The refusal is SPOKEN | captured on the wire to Piper: *"Sorry, the UK connection is down, so I can only play live radio and podcasts."* (`tts.success=true`, 77 chars) |
| Degraded mode is not sticky | restoring the gate returns to `hls/uk/` |

**The tier1/tier3 split is the whole behaviour**, and it lands where decision 3
wanted it: `Desert Island Discs` and `Composer of the Week` PLAY (podcast RSS),
while `Pete Tong` and `Late Junction` REFUSE (no feed → tier3 → gate 3). The box
speaks only in the second case.

Two traps for anyone re-running this (both cost time):
- **Readiness lags the break by ~10-20 s.** The resolver holds a pooled
  keep-alive connection to `www.bbc.co.uk` that keeps answering after
  `/etc/hosts` changes. Poll for `connected:false`; a 12 s sleep is not enough
  and silently tests the healthy path.
- **Drive `/say`, not `/mcp/tools/play_audio`, to observe the spoken phrase.**
  The MCP surface returns the envelope for its caller to voice and never calls
  Piper. Neither the orchestrator nor Piper logs the synthesised text, so the
  only direct evidence is a capture of `POST :8091/speak`.
- A nonsense programme name is the WRONG refusal trigger: the ranker returns
  `unknown_entity` before any resolver call. That is honest behaviour, but it
  exercises none of this change.

### Follow-on 1 — rewind does not work in degraded mode

`liveShim.ts:93` (`buildShimManifest`) and its swap base at `liveShim.ts:209`
both hard-code the UK feed, so a rewind seek while degraded fetches a UK URL and
gets 403. Live playback is unaffected; only rewind.

**This is implementable, not blocked**: the WW feed serves an equivalent
`.rewind.m3u8` (verified 2026-08-06 — HTTP 200, valid `#EXT-X-MEDIA-SEQUENCE`).
Deferred because the swap base is also consumed by the auto-swap and
watchdog-respawn paths, which are riskier than the resolution path and deserve
their own change rather than being swept into this one. Work needed:
thread `feed` into `buildShimManifest`, key `liveShimCache` on
`(stationId, feed)`, and give `masterUrlContentRef` a feed-aware base.

### Follow-on 2 — podcast discovery (gate 2) — MUCH smaller than this issue assumed

**Corrected 2026-08-08 by measurement on the Fusion VM**, with the UK gate
broken (`connected:false`). The framing above — "the podcast half of degraded
mode is about candidate discovery" — overstated the gap:

| Request | Result while degraded |
|---|---|
| `play_audio "The Archers"` | **plays** — `source:"tier1"`, real episode, 810 s |
| `play_audio "The Bottom Line with Evan Davis"` | **plays** — `source:"tier1"` |
| `POST /resolve {kind:"audio"}` (direct) | 503 `vpn_unavailable` |

The orchestrator does **not** reach `audio_search` for a named programme. It
matches the name against the local catalog first, and a catalog hit yields a
tier-1 candidate that returns before the gate at `cascade.ts:131`. The catalog
is local data, so it works with no UK IP at all.

So gate 2 only bites on a **catalog miss** — an on-demand programme the box does
not already know. That is a genuinely narrower problem than "podcast discovery
is broken", and it is exactly the case the spoken refusal now answers. Re-scope
this follow-on to "catalog-miss on-demand search while degraded" and re-measure
how often that actually happens before investing in it.

This correction matters beyond the sizing: it is why the spoken phrase names
podcasts. An earlier pass narrowed the phrase to live radio only, reasoning from
this section's original framing rather than from measurement; the VM run
disproved it.

## Test surface

- `resolver/tests/unit/resolverModule.test.ts:190` already asserts the current
  behaviour (`tier2 skip vpn_unavailable` when VPN is not GB) — that test
  encodes the thing being changed and must be updated deliberately, not deleted.
- New: with readiness stubbed not-GB, assert live radio resolves against the WW
  base and returns a stream rather than throwing; assert on-demand still refuses.
- New: assert the UK base is used when readiness is GB — degraded mode must not
  leak into the healthy path, or UK listeners silently get substituted content.
  **This is the highest-value test in the set**: per decision 2 the box is now
  deliberately silent about substitution, so a leak of the WW base into the
  healthy path would be undetectable by ear until someone noticed the wrong
  programme playing.
- New: assert the degraded announcement fires on an on-demand refusal and does
  **not** fire on a live-radio or podcast turn (decision 3).
- `clearVpnCache()` (`resolver/src/vpn.ts:81`) exists for isolation.
- Reproduce the geo condition without a VPN by pointing the resolver at the WW
  base directly; the measurements above are all reproducible with plain `curl`.

## Where it lives

- `resolver/src/resolver/cascade.ts:12` (`ensureVpnReady`), `:49` (the live gate)
- `resolver/src/tiers/tier2MediaSelector.ts:25` (base URL), `:139`
  (`resolveLiveRadio` fallback)
- `resolver/src/tiers/tier1Rss.ts` — the podcast path, already geo-clean
- `resolver/src/vpn.ts` — the readiness signal driving the mode

## Related

- `01-nord-uk-pool-blacklisted.md` — the incident; this is the third option
  alongside its provider choices, and the only one that does not depend on a
  purchase or a third party
- `02-vpn-block-invisible.md` — the visibility half; see the section above
- `search-improvements/archive/03-never-blind-play` — the precedent for not
  playing something the box cannot vouch for

## Comments

- 2026-09-20 (scratch-loop triage): re-labelled `ready-for-human`. Follow-on 1
  (degraded rewind) is implementable but the issue itself defers it because
  `liveShim.ts`'s swap base is shared with the auto-swap and watchdog-respawn
  paths ("riskier … deserve their own change") — that is a design decision
  (thread `feed` through `buildShimManifest`/`liveShimCache`/`masterUrlContentRef`,
  or accept UK-only rewind while degraded). Follow-on 2 asks for a measurement
  first ("re-measure how often a catalog miss while degraded actually happens")
  — no such data exists yet. The loop criteria (no open design decision; input
  data exists) fail for both.
- 2026-09-21 (Maz, via Claude): **decision — fix degraded rewind across all three
  paths** (resolution, auto-swap, watchdog respawn) in one change rather than
  resolution-only or wontfix; scope in the Status line. Follow-on 2 unchanged.
- 2026-09-21 (scratch-loop, opus-implementer + critic): **follow-on 1 landed.**
  The session's feed is read back from its URL (`liveFeedOfUrl`); a WW session's
  shim URL carries `?feed=ww`; `buildShimManifest(stationId, feed)` fetches the
  WW master/`.rewind.m3u8` and `liveShimCache` is keyed `(stationId, feed)`;
  `masterUrlContentRef` is feed-aware, so the resolution (master→shim),
  auto-swap, live-edge and watchdog-EOF paths all stay on the session's feed.
  UK sessions produce byte-identical URLs (pinned by test). `/live-shim` route
  lifted into `liveShimRoute.ts` so its test hits production. No contract
  change (`make test-contracts` clean). Spec delta
  `openspec/changes/degraded-rewind-feed-aware/` (live-radio; archive owed).
  Outstanding: follow-on 2's catalog-miss-while-degraded measurement.
- 2026-09-21 (scratch-loop): **VM proof of the WW rewind (task 2.3), Fusion VM
  running `radiobox-resolver:debian-trixie-5c8fa45`.** (A) Real shim route
  inside the container: `GET /live-shim/bbc_radio_fourfm.m3u8` → 200, VOD,
  3375 segments on `as-hls-uk-live.akamaized.net/.../live/uk/`;
  `?feed=ww` → 200, VOD, 3375 segments on
  `as-hls-ww.live.cf.md.bbci.co.uk/.../live/ww/` (the WW `.rewind.m3u8`, fetched
  and transformed for real); `?feed=banana` → UK. (B) Resolver pointed at the WW
  base via `RADIOBOX_LIVE_HLS_BASE_URL`: play Radio 4 → mpv on
  `hls/nonuk/.../cfs/bbc_radio_fourfm.m3u8`; `POST /seek {position_s:60,
  mode:relative_back_from_live}` → `{ok:true, rewound_s:60, swapped:true}`,
  mpv on the shim, `/state` duration 21600 / mediaTime 21538; `live_edge` →
  `{ok:true, swapped:true}`, mpv back on the nonuk master. Env restored,
  resolver healthy. (In B the shim URL carries no `?feed=` because the UK and
  WW bases were collapsed — by design, and it still played the WW rewind.)

- 2026-09-22 (Maz, via Claude, batch triage): **decision — the loop runs the follow-on 2 measurement.** Query Loki via the Pi (`ssh radiobox-pi curl …`, the laptop cannot reach :3100 — see memory) over the last 60 days: (1) the `degraded:true` / `connected:false` windows from the resolver's `vpn readiness` line; (2) on-demand (`play_audio` / `audio_search`, non-live) turns inside those windows; (3) of those, how many hit the catalog-miss refusal (503 `vpn_unavailable` / the spoken podcast refusal) vs played from tier 1. Record the counts and the windows in this file's Comments, then relabel `ready-for-human` for the build/wontfix call. No code in this iteration. If there were zero degraded windows in 60 days, say so — that is itself the answer.
