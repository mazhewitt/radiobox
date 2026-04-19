## Why

The vm-service exposes a generic `/action` endpoint that clicks an element by ARIA role and name. To start or control playback, callers must know BBC Sounds-specific UI labels (e.g., click a `button` named `Play`), which would couple the Rust orchestrator to BBC's frontend accessibility strings and leaves no single source of truth for "is something playing?" There is no production consumer yet, so this is the cheap moment to fix the contract: introduce intent-level playback verbs (`play`, `pause`, `stop`) and a canonical playback-state shape at the vm-service boundary, and migrate the existing tests to the new architecture. This unblocks Phase 2's orchestrator↔vm-service wiring and keeps BBC UI drift contained to the VM service.

## What Changes

- Add vm-service HTTP endpoints `POST /playback/play`, `POST /playback/pause`, `POST /playback/stop` that resolve the BBC Sounds media control and invoke it via the a11y tree, returning the resulting playback state.
- Add `GET /playback/state` returning a canonical shape: `{ state: "playing" | "paused" | "stopped" | "loading" | "error" | "idle", mediaTime?, duration?, source?, error? }`, derived from the page's shadow-DOM media element (`readyState`, `paused`, `currentTime`, `duration`, `error`).
- Extend `GET /status` to include `playback` using the same shape, so a single call gives service + browser + playback health.
- Keep `/action`, `/snapshot`, `/evaluate`, `/navigate`, `/search`, `/login` as-is — `/action` is still the right tool for non-playback interactions (e.g., clicking a search-result card). Only the playback usage migrates.
- Migrate the existing vm-service tests that exercise playback via `/action` (the `"POST /action" → {name: "/Play/i"}` path in the integration suite) to drive the new `/playback/*` endpoints. No backward-compat shim is retained.

## Capabilities

### New Capabilities
<!-- None — this change refines an existing capability rather than adding one. -->

### Modified Capabilities
- `browser-control`: add requirements for an explicit playback-action contract (play/pause/stop verbs + canonical playback state), and a requirement that `/status` surfaces playback state alongside browser health.

## Impact

- **Code**: `vm-service/src/index.ts` gains four routes; new module `vm-service/src/playback.ts` encapsulates control resolution and media-element state probing. `vm-service/tests/unit/routes.test.ts` gains coverage for the new endpoints and the state-mapping function.
- **Tests migrated**: `vm-service/tests/integration/bbc-sounds.integration.test.ts` — the `describe('POST /action', …)` block that clicks `{role: 'button', name: '/Play/i'}` is rewritten to call `POST /playback/play` and assert the canonical state shape. `vm-service/tests/unit/routes.test.ts` keeps `/action` coverage (still a supported endpoint for non-playback clicks) and adds parallel coverage for `/playback/*` and `/playback/state`.
- **APIs**: New HTTP surface under `/playback/*`. `/status` response shape gains a `playback` field.
- **Dependencies**: None new; uses existing Playwright primitives (`getByRole`, `evaluate`).
- **Consumers**: The forthcoming Rust orchestrator (Phase 2) will call `/playback/*` from day one — no `/action`-based playback path to retire.
- **Scope kept out**: seek, volume, skip-forward/back, live-pause semantics — deferred until a concrete voice command requires them.
