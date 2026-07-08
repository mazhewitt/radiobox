# `make spotify-auth` without PI_HOST strands the token — recovery silently doesn't recover

Status: needs-triage
Priority: medium
Reported: 2026-07-08
Reporter: mazda (prod — observed during the 2026-07-08 recurrence diagnosis)

## Symptom

After the 2026-06-27 revocation, `make spotify-auth` was run on 2026-07-06 19:20
**without `PI_HOST`**. It exited successfully — but the fresh token only landed in
the laptop repo root (`./spotify-token.json`). The Pi kept the dead Jun-27 token
and stayed degraded for two more days, despite the operator reasonably believing
they had fixed it. Bonus hazard: the stranded local copy is exactly the
refresh-token reuse-detection landmine the tool itself warns about.

## Why the happy path fails closed

1. **Local-write mode looks like success.** `spotify_auth.rs` prints scp/install
   instructions and a landmine warning, but the exit code is 0 and the mint
   *felt* like the fix. The manual 4-command copy sequence is easy to skip.
2. **No deploy path exists for real tokens** (by design):
   `env_rendering/tasks/main.yml` seeds `{}` with `force: false` on prod. A
   stranded laptop token is never picked up by `make deploy-pi`/`update-pi`.
3. **Degraded is sticky until restart.** `SpotifyClient` reads the token file
   only at construction; `do_refresh` uses the in-memory `guard.persisted`
   (`spotify/token.rs`). Even a correctly scp'd new token does nothing until
   `radiobox-orchestrator` is restarted — a step neither the tool nor the Make
   help text performs or mentions after `--pi-host` delivery.

## Proposed fix (pick during triage)

a. **Make delivery the default.** `make spotify-auth` defaults
   `PI_HOST` to the prod host (overridable, `PI_HOST=` to opt out into local-write
   mode with an explicit `--local` flag). Local-write becomes the deliberate
   exception rather than the accidental default.
b. **Restart after delivery.** In `deliver_to_pi`, after the
   `scp + sudo install + rm` sequence, run
   `ssh <target> sudo systemctl restart radiobox-orchestrator` (or print a
   loud post-delivery instruction if auto-restart feels too aggressive).
c. **Self-heal on token replacement (removes the restart requirement entirely):**
   when a refresh is attempted while degraded — or fails 4xx — re-stat the token
   file; if `obtained_at` on disk is newer than the in-memory token, reload and
   retry once before flipping/keeping degraded. Then a bare scp heals the box
   on the next voice command, and `token-events.jsonl` records the transition.

(a) + (c) together close the trap completely; (b) is the cheap stopgap.

## Test surface

- `spotify_auth.rs` already has a `CommandRunner` test seam
  (`deliver_to_pi_leaves_no_local_token_copy`) — extend for the restart step /
  default-host behaviour.
- (c): unit test against the mock accounts server — construct client from token
  file A (revoked → 400), overwrite file with token B (accepted), assert next
  call succeeds without reconstructing the client.

## Comments
