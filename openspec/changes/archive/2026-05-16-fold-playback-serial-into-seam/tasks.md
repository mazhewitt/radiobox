## 1. Add failing concurrency contract test (vm)

- [x] 1.1 Create `resolver/tests/playback.concurrent.test.ts` that initializes the playback module with `audioOut=null`, fires ≥10 concurrent promises across a random mix of `startPlayback` / `stopPlayback` / `pausePlayback` / `unpausePlayback` / `duckPlayback` / `restorePlayback`, and asserts: (a) no promise rejects with a null-mpv or closed-IPC error, (b) the final `getState().state` is one of `idle | stopped | playing | paused`.
- [x] 1.2 Run the test and confirm it fails today against `pausePlayback`/`unpausePlayback`/`duckPlayback`/`restorePlayback` (the four functions that bypass `playbackSerial`). Capture the failure mode in the test commit message so the red→green transition is traceable.

## 2. Inline `createSerial` into `playback.ts` (vm)

- [x] 2.1 Move the body of `createSerial` from [resolver/src/serialize.ts](resolver/src/serialize.ts) into [resolver/src/playback.ts](resolver/src/playback.ts) as a module-private function (or inline-IIFE assigned to `playbackSerial`). Keep the existing `playbackSerial = createSerial()` declaration site at line 88; only the source of the helper moves.
- [x] 2.2 Delete [resolver/src/serialize.ts](resolver/src/serialize.ts) and remove the `import { createSerial } from './serialize.js'` line in `playback.ts`.
- [x] 2.3 Update the doc-comment on the inlined helper to document the no-reentrancy rule (callers inside an already-serialized body must invoke `*Body` directly, not the public function).
- [x] 2.4 Run `tsc --noEmit` in `resolver/` and confirm no other module imports from `./serialize.js`.

## 3. Wrap the four unserialized mutating functions (vm)

- [x] 3.1 Rename the body of `pausePlayback` to `pausePlaybackBody` (private) and replace the public `pausePlayback` with `return playbackSerial(() => pausePlaybackBody())`. Match the pattern at `startPlayback` ([resolver/src/playback.ts:884-888](resolver/src/playback.ts#L884-L888)).
- [x] 3.2 Apply the same wrap pattern to `unpausePlayback`.
- [x] 3.3 Apply the same wrap pattern to `duckPlayback` (returns `DuckResult`, not `PlaybackState` — preserve the return type through the wrapper).
- [x] 3.4 Apply the same wrap pattern to `restorePlayback` (returns `RestoreResult`).
- [x] 3.5 Re-run the concurrency contract test from task 1.1 and confirm it now passes.

## 4. Update the playback spec (vm)

- [x] 4.1 Merge the delta in `openspec/changes/fold-playback-serial-into-seam/specs/playback/spec.md` into `openspec/specs/playback/spec.md` (this happens at archive time, not during apply; verify the delta still applies cleanly with `openspec verify --change fold-playback-serial-into-seam`).

## 5. Regression and deploy (vm)

- [x] 5.1 Run the full resolver test suite (`cd resolver && pnpm test`) and confirm no existing playback test regresses from the new serialization (look in particular for tests that assumed pause/duck could overlap with start — none expected).
- [x] 5.2 Run `make test-all` to exercise both local and UTM paths.
- [x] 5.3 Rebuild and redeploy the resolver Quadlet image to UTM (`make deploy-utm`) and smoke-test: `/play` → wake-word duck mid-play → `/stop`, confirming no orphaned mpv and no `IPC socket closed` errors in the resolver logs.
- [x] 5.4 Close `.scratch/architecture-deepening/03-playback-serial-invariant.md` (delete or mark resolved), noting in the closing line that the implemented scope corrected the scratch issue's assumption about `playRoute.ts` being the caller threading `createSerial`.
