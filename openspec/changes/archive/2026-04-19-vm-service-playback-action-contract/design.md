## Context

The vm-service today ([vm-service/src/index.ts](vm-service/src/index.ts)) exposes a generic set of browser primitives: `/navigate`, `/snapshot`, `/action` (click by role+name), `/search`, `/evaluate`, `/login`, `/status`. Playback on BBC Sounds is reachable via `/action` with `{ role: "button", name: "Play" }`, but the BBC media element lives inside a shadow-DOM web component, and its state (playing / paused / buffering / errored) is only discoverable via `/evaluate` with a hand-written script.

Two real problems follow:

1. **Label coupling** — the Rust orchestrator (Phase 2, [crates/](crates/)) would need to embed BBC-specific ARIA names ("Play", "Pause", possibly localisation variants) to control playback. That's BBC frontend knowledge leaking across a language boundary.
2. **No canonical state** — "is it actually playing?" today requires bespoke `/evaluate` scripts at the call site. Multiple callers (orchestrator, integration tests, future voice feedback) would each reinvent the probe.

Constraints:
- Solo developer, Phase 2 (per [CLAUDE.md](CLAUDE.md)) — avoid over-design. No production system exists, so there is no backward-compat tax: existing tests get rewritten to the new architecture rather than running against a shim.
- The vm-service must remain a thin layer; complex policy belongs in the Rust orchestrator.
- `/action`, `/snapshot`, `/evaluate`, `/navigate`, `/search`, `/login` stay — they're used for non-playback flows (e.g., clicking a search-result card) and for debugging.
- Accessibility-tree-first discipline from [openspec/specs/browser-control/spec.md](openspec/specs/browser-control/spec.md) must be preserved for control; state probing of shadow-DOM media elements is an accepted exception because media-element state is not exposed in the a11y tree.

## Goals / Non-Goals

**Goals:**
- Give the orchestrator intent-level playback verbs (`play`, `pause`, `stop`) that work on any BBC Sounds play page without knowing ARIA labels.
- Expose a single canonical playback-state shape, derived at the VM from the actual `HTMLMediaElement`, reusable by `/status` and by the dedicated `/playback/state` endpoint.
- Cut the playback usage of `/action` cleanly: rewrite the affected tests against the new endpoints; no dual-path or compatibility shim.
- Make the new endpoints testable without a live BBC page — state derivation must be unit-testable as a pure function over a snapshot object.

**Non-Goals:**
- Seek, volume, live-rewind, skip-forward/back, playlist/queue semantics — deferred until a concrete voice command needs them.
- Any orchestrator-side changes — there is no consumer yet; those will come in the orchestrator↔vm-service wiring change.
- Cross-site (non-BBC) playback support — the contract is specified against BBC Sounds pages.
- TTS ducking, volume mixing, or any audio-pipeline concerns — these live on the Pi / Mac Studio, not the VM.

## Decisions

### Decision 1: Semantic endpoints vs. generic verb parameter
Add `POST /playback/play`, `POST /playback/pause`, `POST /playback/stop` as separate routes, not a single `POST /playback { verb: "play" }`.

**Why:** Separate routes keep the fastify schema narrow per route, make OpenAPI-ish discovery trivial, and make orchestrator code (future Rust client) map 1:1 to functions. A verb field just adds a validation branch for no concrete win in a 3-verb surface.

**Alternatives considered:** Single `/playback` with `{ verb }` (rejected: adds parsing with no payload payoff); reusing `/action` with a magic alias table (rejected: hides intent, keeps label coupling, doesn't give us state).

### Decision 2: Canonical playback-state shape
Return `{ state, mediaTime?, duration?, source?, error? }` where `state ∈ { "playing", "paused", "stopped", "loading", "error", "idle" }`. This shape is reused by `GET /playback/state` and embedded as `playback` in `GET /status`.

State mapping from the media element:
- `!element` or no BBC page loaded → `idle`
- `element.error` set → `error` (with `error.code`/`error.message`)
- `element.readyState < 2` and not paused → `loading`
- `element.paused === true` and `currentTime === 0` → `stopped`
- `element.paused === true` → `paused`
- otherwise → `playing`

**Why:** Six states cover what the orchestrator actually needs to reason about ("do I need to retry? tell the user? do nothing?"). Richer transport states (HAVE_CURRENT_DATA vs HAVE_FUTURE_DATA) are noise at this boundary.

**Alternatives considered:** Mirror raw `HTMLMediaElement` fields (rejected: pushes interpretation work to every caller); boolean `isPlaying` only (rejected: can't distinguish loading from errored, which is the orchestrator's next concrete question).

### Decision 3: Shadow-DOM probe is permitted and centralised
Playback state derivation executes a single `page.evaluate` that walks shadow roots to find the first `<audio>`/`<video>` element and extracts `readyState`, `paused`, `currentTime`, `duration`, `error`, `currentSrc`. The script lives in `vm-service/src/playback.ts` and is the only place that knows the DOM shape.

**Why:** The media element is inside a BBC web component; the a11y tree doesn't expose its state. Centralising the probe means when the BBC DOM changes, only one file moves. This is consistent with the "BBC UI drift contained to the VM service" motivation in the proposal.

**Alternatives considered:** Require callers to use `/evaluate` with their own scripts (rejected: duplicates the drift-absorption cost); listen to BBC JS events (rejected: event names are undocumented and brittle).

### Decision 4: Verbs resolve the play/pause control via the a11y tree
`/playback/play`, `/playback/pause`, `/playback/stop` find the media control button by ARIA role + a small list of accepted accessible names (e.g., `["Play", "Pause", "Stop", /Play .*/]`), then click. After the click, they poll `/playback/state` for up to ~2s to confirm the transition, and return the resulting state. "Stop" falls back to "Pause + seek to 0" if no stop control exists (common on live streams).

**Why:** Keeps the accessibility-first discipline at the control boundary, while isolating the list of acceptable names to one module. Post-click confirmation gives callers a single round-trip that answers "did it work?"

**Alternatives considered:** Directly invoke `element.play()` / `element.pause()` via `/evaluate` (rejected: bypasses the real user path that BBC's analytics and DRM flows assume; risks silent breakage); click without confirmation (rejected: orchestrator would need to poll anyway — better to absorb that latency once, at the VM).

### Decision 5: `/status` embeds playback; no new top-level shape
`GET /status` gains a `playback` field containing the same state object. Existing fields are unchanged.

**Why:** A single "is everything OK?" call is a common orchestrator pattern. Embedding avoids a second round-trip for the overwhelmingly common case.

**Alternatives considered:** Leave `/status` alone and require a second `/playback/state` call (rejected: every heartbeat becomes two HTTP calls for trivial savings in payload).

## Risks / Trade-offs

- **BBC DOM drift** → the shadow-DOM probe breaks silently. *Mitigation:* unit test the probe against a fixture of the BBC shadow-DOM shape; integration test runs against live BBC once per CI pass and surfaces state = `error` with a distinguishable error code if the probe finds no media element.
- **Accepted ARIA names drift** → "Play" gets localised or renamed. *Mitigation:* the accepted-names list lives in one module; integration test asserts play-after-navigate transitions past `loading`. Add a regex fallback matching `/^(Play|Resume)/i`.
- **2s confirmation poll masks slow network** → an orchestrator call returns `loading` while playback is starting on a slow VPN. *Mitigation:* documented in the spec — callers SHOULD treat `loading` as a non-terminal success and re-query state, not retry the verb.
- **Live streams lack a true "stop"** → `/playback/stop` becomes "pause + seek 0" on live. *Mitigation:* document in the spec; acceptable because live stop and live pause are functionally equivalent from a user perspective (both silence the speaker).
- **Test migration risk** → the existing integration test relies on `/action` to trigger play; rewriting it against `/playback/*` is the only coverage we have for playback. *Mitigation:* keep the migrated integration test structurally close to the original (navigate → act → assert state) so a regression in the underlying Playwright/BBC path looks the same as before, and add unit coverage for the new endpoints so a VPN-less dev loop still catches route-level regressions.
