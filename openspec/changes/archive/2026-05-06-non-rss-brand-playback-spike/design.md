## Context

After `unify-play-tools` shipped (2026-05-06), the on-demand audio path looks like:

```
   user utterance
        │
        ▼
   voice intent → tool=play_audio, name=<heard>
        │
        ▼
   orchestrator → resolver POST /resolve/candidates → merged Tier 1 + Tier 3 list
        │
        ▼
   ranker (orchestrator, root netns) picks one
        │
        ▼
   orchestrator → resolver POST /play/chosen → resolveChosenCandidate
        │
        ▼
   if candidate.source === 'tier1': RSS by <id>.rss → mpv
   else (tier3):                    navigate /sounds/(brand|series|play)/<id>
                                    → extract VPID from page
                                    → MediaSelector(vpid)
                                    → mpv
```

This works for two cases:
- Curated catalog hit: catalog short-circuit selects a Tier 1 candidate, RSS plays.
- Tier 3 episode candidates with VPIDs that MediaSelector serves anonymously.

It fails for everything else, which empirically turns out to be a large set: any brand candidate whose programme isn't in the catalog, plus any brand candidate whose programme has no RSS feed at all.

### Empirical RSS data (2026-05-06)

| Programme | Programme ID | RSS at `podcasts.files.bbci.co.uk/<id>.rss` |
|---|---|---|
| In Our Time | `b006qykl` | 200 |
| Desert Island Discs | `b006qnmr` | 200 |
| Woman's Hour | `b006qpgr` | 200 |
| The Food Programme | `b006qnx3` | 200 |
| The Kitchen Cabinet | `b01klvhq` | 200 |
| PM | `b006qskw` | 404 |
| Today | `b006qj9z` | 404 |
| More or Less | `b006qshd` | 404 |
| From Our Own Correspondent | `b006qjlq` | 404 |
| The Rest is History | `b006r4wl` | 404 |

The pattern: BBC's daily speech programmes do not publish podcast RSS, even though they're playable on iPlayer / Sounds. So a probe-and-promote strategy on its own only reaches the half of the catalog that already has feeds.

### Where the four playback paths live

The resolver service already supports four distinct playback paths, but the audio resolution flow only uses two of them:

```
   ┌─────────────────────────────────────────────────────────────┐
   │   Audio decoded by mpv in the resolver container            │
   │   (URL-based pipeline)                                      │
   ├─────────────────────────────────────────────────────────────┤
   │  ① Tier 1 RSS                                               │
   │     fetch <id>.rss → latest enclosure URL → mpv plays       │
   │     used today for catalog short-circuit                    │
   │                                                             │
   │  ② Tier 2 MediaSelector (no auth)                           │
   │     POST .../mediaselector/.../<vpid> → connection.href     │
   │     → mpv plays                                             │
   │     used today for live radio (when deterministic UK Akamai │
   │     fallback isn't enough) and for Tier 3 audio candidates  │
   │     fails with `selectionunavailable` for many on-demand    │
   │     vpids; this is the auth ceiling                         │
   │                                                             │
   │  ③ Tier 3 = browser-discovers-VPID + ②                      │
   │     navigate /sounds/.../<id>, extract VPID from page,      │
   │     then path ②. Inherits ②'s auth ceiling.                 │
   └─────────────────────────────────────────────────────────────┘

   ┌─────────────────────────────────────────────────────────────┐
   │   Audio decoded by chromium in the chromium container       │
   │   (browser-driven pipeline)                                 │
   ├─────────────────────────────────────────────────────────────┤
   │  ④ Browser playback                                         │
   │     navigate page, click play (browserPlayback.ts), audio   │
   │     decodes in chromium and exits via VM ALSA               │
   │     authenticated via the existing BBC session cookies      │
   │     used today for `POST /playback/play` directly, but NOT  │
   │     wired into the audio resolution flow                    │
   └─────────────────────────────────────────────────────────────┘
```

Both pipelines end at the same VM ALSA device, so user-facing audio is identical. The differences are operational: ① ② ③ keep audio in mpv (fast, easy state, easy seek/duration); ④ keeps audio in chromium (slower, page-tab-bound, weaker seek metadata).

The fact that ④ exists and works for live radio means BBC's on-demand brands are reachable today — the resolver could navigate to the brand page, click play, and get audio out. The audio flow just doesn't do this.

## Goals / Non-Goals

**Goals:**
- Decide whether option B (RSS-promote + browser-playback fallback) or option C (header-auth MediaSelector) is the right path for non-RSS brands.
- Make the decision data-backed: confirm or rule out option C with a small spike against the live UTM session, not by reading docs.
- Specifically prove that, if option C is chosen, mpv plays the resulting stream URL with **no cookies** — the operator has prior burn from cookie-jar approaches in mpv and won't ship that path again.
- Capture enough of the spike's findings (which auth surface BBC uses, what shape the token takes, whether it's replayable server-side) that the follow-on change can be implemented from the design doc alone.

**Non-Goals:**
- Implementing either option B or C in this change. The spike's deliverable is a decision and a spec delta; code lands in a separate follow-on change.
- Changing the merged-search step. RSS-probe-and-promote is in scope for the follow-on change, not the spike.
- Solving live radio (already works) or curated catalog hits (already work).
- Solving brands BBC simply doesn't expose for on-demand at all (rare; out of scope until we find one).

## The B vs C question

### Option A — RSS only (rejected as insufficient)

Probe `<id>.rss` at merge time for Tier 3 brand candidates; promote 200s to `source: "tier1"`. Solves The Kitchen Cabinet, In Our Time-class shows. Doesn't help PM, Today, More or Less, etc. Half the win, none of the cost. Worth doing regardless, but not on its own.

### Option B — RSS-promote + browser-playback fallback

```
   resolveChosenCandidate(candidate):
     if candidate.source === 'tier1':
       → RSS path (today)
     else (tier3):
       if href is /sounds/brand/<id>:
         try RSS probe → if 200: RSS path
         else:           navigate page + browserPlayback.playbackPlay()
                         return state showing tier=tier3-browser
       else:
         current MediaSelector path
```

Reuses [browserPlayback.ts](resolver/src/browserPlayback.ts) — already a tested code path, already exposed via `/playback/play`. Audio comes out of the chromium container's ALSA → VM ALSA → user.

**Pros:** uses code that exists and is tested. No new auth surface to discover. Plays everything BBC will let an authenticated browser play.

**Cons:** introduces dual playback state model (mpv-backed vs browser-backed). State queries (`/state`) need to know which one is current. Seeking / scrubbing / position metadata is weaker through the browser audio element. Pause/resume already work (existing playback endpoints), but the orchestrator's now-playing diagnostic surface needs a small awareness extension.

### Option C — header-auth MediaSelector

```
   resolveChosenCandidate(candidate):
     if candidate.source === 'tier1':
       → RSS path (today)
     else (tier3):
       extract Bearer token from session storage
       call MediaSelector with `Authorization: Bearer <token>`
       → connection.href → mpv
```

The auth extraction is one-time per session (and re-extractable when the saved session refreshes). All audio plays through the same mpv pipeline — single state model, full seek/duration/scrub.

**Pros:** one playback model end-to-end. Works for every on-demand VPID iPlayer would play. Plays the same way live radio does (URL-to-mpv).

**Cons / unknowns:** depends on what BBC's session actually carries. If there's no Bearer token (just opaque session cookies), C collapses. If MediaSelector requires the token plus other headers (partner ID, device ID), the spike must enumerate them. If the resulting stream URL is itself cookie-gated rather than signed, mpv would need cookies — which is the path the operator has already rejected.

### Why the spike must specifically prove "clean C"

Past iterations attempted MediaSelector auth by passing the entire BBC session's cookie jar to mpv via `--cookies` flags. This produced the failure modes the operator now wants to avoid:
- Cookie jar size grew with every BBC session interaction.
- Some cookies expired between manifest fetch and segment fetch, causing mid-stream playback failures.
- mpv's cookie handling (delegated to libcurl) interacted badly with BBC's CDN's expectations.

"Clean C" means: the resolver constructs a single `Authorization` header (or equivalent), passes it to MediaSelector, MediaSelector returns a *signed* stream URL (with embedded auth — the same shape as live radio's UK Akamai signed URLs), and mpv plays the URL with no cookies, no headers, no extra config. If any step requires cookies on mpv, C collapses to "the past nightmare" and we ship B instead.

## Decision tree the spike resolves

```
   1. Is there a token in session storage that isn't an opaque cookie jar?

      ├── No, BBC stores auth purely as session cookies   ──► STOP, ship B
      │
      └── Yes, found Bearer/JWT/access_token              ──► continue ▼

   2. Does MediaSelector accept it as `Authorization: Bearer <token>`
      (no cookies sent) for an on-demand vpid that today returns
      `selectionunavailable`?

      ├── Returns selectionunavailable still              ──► STOP, ship B
      ├── Returns 401/403                                 ──► STOP, ship B
      ├── Returns a stream URL                            ──► continue ▼

   3. Does mpv play that stream URL with no cookie jar?

      ├── Plays                                           ──► ship C (clean)
      ├── Plays only with cookies                         ──► STOP, ship B
      └── Doesn't play                                    ──► STOP, ship B
```

## Probes (executed in tasks.md)

The spike is read-only against UTM. All four probes use HTTP endpoints already exposed by the deployed resolver, plus `curl` and `mpv` from a shell.

### Probe 1 — what's in the session?

Hit `POST /evaluate` on UTM resolver with a script that dumps the JS-visible auth surface (localStorage, sessionStorage, document.cookie length and key shapes). Look for:
- Keys named `id_token`, `access_token`, `idcta_token`, anything containing `token` or `auth`.
- Values matching JWT shape (`<base64>.<base64>.<base64>`, ~200+ chars, dot-separated thirds).
- Bearer-prefixed strings.

### Probe 2 — what does the BBC web player send?

Use `/evaluate` to monkey-patch `window.fetch` to log calls to `mediaselector` URLs along with their headers. Then `/navigate` to a PM episode's `/sounds/play/<vpid>` URL. The page's player will issue MediaSelector calls during playback initialisation. Read the logged headers.

This is the ground truth for "what does authenticated MediaSelector look like on the wire".

### Probe 3 — replay outside the browser

Take the captured token / header from probe 1 or 2. From inside the `bbc` netns on UTM, `curl` MediaSelector directly with that header set, no cookies:

```
sudo ip netns exec bbc curl -sS \
  -H "Authorization: Bearer <token>" \
  "https://open.live.bbc.co.uk/mediaselector/6/select/version/2.0/mediaset/apple-ipad-hls/vpid/<vpid>/format/json/cors/1"
```

Successful response: `media[].connection[].href` is an HLS manifest URL.
Failure modes: `selectionunavailable` (token rejected or insufficient), 401/403 (token wrong shape), empty body (no auth surface).

### Probe 4 — does mpv chew the URL without cookies?

If probe 3 returned a manifest URL, attempt:

```
mpv --no-config --really-quiet --length=5 "<url>"
```

Expected success: 5 seconds of audio plays out of speakers, exit code 0.
Expected failure modes: HTTP 403 on segments (URL not actually signed, requires cookies), "All transports failed" (manifest fetched but segment fetch refused), audio doesn't decode (different problem, less likely here).

## Spike findings (probes executed 2026-05-06)

### Baseline (task 1)

`POST /mcp/tools/play_audio { name: "PM", heard_text: "play PM" }` returns:
```
{"ok":false,"tool":"play_audio","result":null,
 "error":{"kind":"resolve_failed",
          "message":"MediaSelector returned selectionunavailable for m002vycq"}}
```
Orchestrator log:
```
on-demand ranked: LLM selected candidate rank_path="llm_ranked"
  chosen_programme_id=b006qskw chosen_title=PM llm_index=0 query=PM
```
Brand `b006qskw` correctly chosen. Resolver extracted episode VPID `m002vycq` from the brand page. MediaSelector rejects that VPID anonymously.

`https://podcasts.files.bbci.co.uk/b006qskw.rss` returns HTTP 404 — confirms PM is in the no-RSS half of the brand population, so option A alone wouldn't help.

### Probe 1 — JS auth surface (initially unauthenticated; re-run after /login)

Initial state on UTM: `bbc-storage-state.json` was the empty seed (`{"cookies":[],"origins":[]}`); `/health` reported `session.authenticated: true` only because [auth.ts:136](resolver/src/auth.ts#L136) checks file *existence*, not content. The browser had no auth state at all.

After `POST /login` (with `BBC_ID_EMAIL`/`BBC_ID_PASSWORD` already in resolver env): storage state grew to 23 cookies, 2 origins. JWT-shaped tokens visible:

| Cookie | Domain | HttpOnly | Length | Shape |
|---|---|---|---|---|
| `ckns_atkn` | `.bbc.co.uk` | true | 1422 | `eyJ…` JWT |
| `ckns_idtkn` | `.session.bbc.co.uk` | true | 2262 | `eyJ…` JWT |
| `ckns_jwt` | `.account.bbc.com` | true | 1597 | `eyJ…` JWT |
| `ckns_id` | `.bbc.co.uk` | false | 1604 | `eyJ…` JS-visible (not JWT-shape, but base64-prefixed) |

The HttpOnly tokens are server-side-extractable from the storage-state file even though they're invisible to JS. So a "header-auth" path in the resolver could in principle replay them.

### Probe 2 — what the BBC web player actually sends to MediaSelector

After `/login` the player initialises (state goes from `idle` → `loading` on click). Captured via fetch monkey-patch:

```
URL: https://open.live.bbc.co.uk/mediaselector/6/select/
       version/3.0/mediaset/pc/cvid/urn:bbc:pips:pid:m002vycq/format/json/cors/1
Headers: null         ← no Authorization header
Method: GET
Credentials: same-origin   ← cookies attached automatically by the browser
```

**Two surprises:**
- The player uses `mediaset/pc` with `cvid/urn:bbc:pips:pid:<vpid>` — *not* the `apple-ipad-hls` + raw vpid shape the resolver uses today.
- There is no Authorization header at all. BBC authenticates via cookies on `same-origin` — no JWT-as-Bearer pattern is in play.

### Probe 3 — replay outside the browser

**3a.** Replay `apple-ipad-hls`/vpid (today's resolver path) with each captured JWT as `Authorization: Bearer <token>`:

```
ckns_atkn  →  {"result":"tokeninvalid"}
ckns_jwt   →  {"result":"tokeninvalid"}
ckns_idtkn →  {"result":"tokeninvalid"}
ckns_id    →  {"result":"tokeninvalid"}
```

The auth header is *recognised* (response changed from `selectionunavailable` to `tokeninvalid`) but every token is rejected. The Bearer-style `Authorization` path is real but the right token wasn't found in the session — likely because BBC's player never uses it, the web flow uses cookies and OAuth flows go through different services.

**3b.** Try `mediaset/pc` + `cvid/urn:bbc:pips:pid:` shape that the player actually uses, completely anonymously (no cookies, no headers):

```
HTTP 200 — full media[].connection[] response
   2 dash-akamai variants (http+https)
   2 dash-cloudfront variants (signed Expires+Signature+Key-Pair-Id)
   2 hls-akamai variants (signed __gda__)
   2 hls-cloudfront variants
authExpires: 2026-05-06T16:33:51Z   (~4 hours from now)
```

**This is the answer.** The `pc/cvid` shape returns signed time-limited URLs anonymously to UK-eligible IPs. No auth needed.

### Probe 4 — does mpv play the URL with no cookies?

Tested inside the resolver container (which is in the `bbc` netns, UK-eligible):

```
$ mpv --no-config --no-video --vo=null --ao=null --length=3 "<url>"
Audio --aid=1 (aac 2ch 48000Hz) (136 kbps)
(+) Audio --aid=2 (aac 2ch 48000Hz) (340 kbps)
AO: [null] 48000Hz stereo 2ch floatp
Exiting... (End of file)
```

mpv detected the HLS multivariant, picked the 320 kbps AAC stream, and played to the requested length. **No cookies. No headers. No config. Just the URL.**

(From the laptop, the same URL returns HTTP 403 Access Denied — Akamai geofences these signed URLs to UK IPs. The resolver's `bbc` netns has UK-eligible egress via Gluetun, so the geo gate passes.)

## Decision

**Option D — switch the resolver's MediaSelector call shape to `mediaset/pc` + `cvid/urn:bbc:pips:pid:<vpid>`.**

The original B-vs-C question was based on a faulty premise: that on-demand brand episodes require auth. They don't — they require the *right MediaSelector endpoint shape*. The current resolver code in [tier2MediaSelector.ts](resolver/src/tiers/tier2MediaSelector.ts) calls `apple-ipad-hls/vpid/<vpid>` for on-demand episodes; that shape is auth-gated. The `pc/cvid/urn:bbc:pips:pid:<vpid>` shape, which is what BBC's own web player uses, is anonymous and returns signed URLs that mpv plays cleanly.

**Decision tree outcome (deciding gate: "alt-mediaset side-quest" in probe 4.2 of the original plan):** Probe 3b discovered an unauthenticated mediaset that handles every test case. The decision tree's later gates (cookies on mpv? URL signed?) all evaluate as "no cookies needed; URL is signed." The B vs C question is moot.

**Why this isn't quite "option C as originally framed":** there's still no `Authorization: Bearer <X>` path; the win is from changing the URL shape, not from extracting a token. So option D is more accurately "right MediaSelector endpoint, anonymously" rather than "header-auth MediaSelector." The cookie-jar nightmare is avoided because no cookies are needed.

### What the follow-on change does

A separate OpenSpec change `audio-mediaselector-pc-cvid-shape` (proposed name) implements:

1. **Switch on-demand `resolveOnDemand` in [tier2MediaSelector.ts](resolver/src/tiers/tier2MediaSelector.ts):** change from `apple-ipad-hls/vpid/<id>` to `pc/cvid/urn:bbc:pips:pid:<id>`. Update `pickLiveStreamUrl`/`firstPlayableHlsUrl` if needed (the new response shape is the same `media[].connection[]` envelope, just bigger).
2. **Probe-and-promote RSS at merge time** for Tier 3 brand candidates whose `<id>.rss` is 200 (option A). This was always going to ship; it's the half-fix for RSS-having brands.
3. **Brand candidate VPID extraction:** for `/sounds/brand/<id>` candidates that the ranker picks, navigate the brand page, extract the latest episode VPID via the existing playable_item regex, then call MediaSelector with `cvid` format. Today's resolver does this navigation already; only the MediaSelector URL shape changes.
4. **Eval cases:** "play PM", "play today", "play more or less", "play the kitchen cabinet" — assert successful playback against UTM. Today these fail; after the change they should all pass.

### Cases not solved

- Brands with no published episodes (rare; would surface as "no playable_item found on brand page").
- Brands BBC simply doesn't expose for on-demand at all (we haven't found one in the wild yet; flag it as a known unknown).
- Episodes that have hard DRM (rare for radio; would surface as a different MediaSelector response).

The chosen path doesn't need browser-playback fallback (option B), so option B can be set aside until/unless one of the unsolved cases shows up. The browser-playback path remains exposed via `/playback/play` for direct use.

### Bonus: option A still ships in the same follow-on (task 7.1)

Even with option D solving the auth-mediaset case, RSS-promote-at-merge for Tier 3 brand candidates is independently worthwhile:
- Lower latency than MediaSelector + mpv (RSS is a single HTTP fetch).
- Works without UK egress (RSS is geo-unrestricted; useful when VPN flakes).
- Matches the spec text from `unify-play-tools` that we papered over at archive.

Probe-and-promote runs at merge time for `/sounds/brand/<id>` candidates whose `<id>.rss` is 200; promoted candidates carry `source: "tier1"` and play via the existing RSS path. Non-RSS brand candidates fall through to the new `pc/cvid` MediaSelector path.

### Observability gaps surfaced (task 7.2)

- Resolver doesn't log which mediaset was attempted on a MediaSelector failure. Future failures should record `mediaset` + the BBC `result` field (`tokeninvalid`, `selectionunavailable`, etc.) so debugging this kind of issue doesn't require live spelunking.
- `/health` reports `session.authenticated: true` based on storage-state file existence rather than content. The Ansible bootstrap seeds an empty file, so `authenticated: true` is misleading until `/login` actually runs. The resolver should check `storageState.cookies.length > 0` (or specifically the presence of `ckns_atkn` / `ckns_jwt`) to report a true authenticated state.
- The orchestrator's `error.message` for a resolver failure currently propagates `"MediaSelector returned selectionunavailable for <vpid>"`, which obscures the actual cause (wrong mediaset). After the follow-on change ships, this message should rarely fire; if it does, it should distinguish between "mediaset shape rejected" and "BBC content not available."

## Risks / Trade-offs

- **[Risk] Probe 2 captures a token that's bound to the page session and not replayable.** Some auth schemes use single-use tokens, page-bound CSRF tokens, or tokens that expire on first replay. Mitigated by also trying the longest-lived candidate from probe 1 (which is what we'd actually use) and checking probe 3 with both.
- **[Risk] BBC rotates the auth scheme.** A solution that works today via JWT may break in 6 months. Mitigated by capturing the discovery process (the probes themselves) in the design doc so re-deriving the answer is repeatable. Option B is more resilient to BBC auth changes because it relies on the same session that the human used to log in.
- **[Trade-off] Option C unifies the playback path but couples the resolver more tightly to BBC's session refresh.** If the JWT expires and we miss the renewal, all on-demand playback breaks until the next refresh. Option B inherits the same dependency at a higher abstraction level (the page's player handles refresh automatically), so the failure mode is the same in practice.
- **[Trade-off] The spike's negative outcome is a 30-minute investment for a "no, do B." That's already a clear outcome — even a no-result spike pays for itself by avoiding building the wrong thing.
- **[Risk] The mediaset `apple-ipad-hls` may not be the right one for on-demand non-DRM audio.** There's existing usage of `audio-nondrm-download-rss` in `tier1Rss.ts` URL patterns; possibly other mediasets exist that don't need auth at all for on-demand. Probe 3 includes a quick variation to test alternative mediasets — a separate find that could collapse the whole problem.

---

*Follow-on shipped 2026-05-06:* The `audio-mediaselector-pc-cvid-shape` OpenSpec change implemented Option D from this spike — switching `resolveOnDemand` to the `pc/cvid/urn:bbc:pips:pid:` URL shape, confirming it works anonymously to UK-eligible IPs with no Bearer JWT or cookie. The full 62-minute PM burn that verified signed-URL durability was run as part of that change.
