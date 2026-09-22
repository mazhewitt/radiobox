# Orchestrator tests hand-write every `Config` field — 4 duplicate literals and counting

Status: done (implemented 2026-09-21; decided 2026-09-21, Maz: **`Config::test_default()` behind a `test-support` cargo feature** on `radiobox-orchestrator`, mirroring `radiobox-common`'s precedent; call sites become `Config { <fields that matter>, ..Config::test_default() }`; no `impl Default` on the production type)
Reported: 2026-08-02
Reporter: critic (surfaced reviewing the `.scratch/voice-help/05` TTS taxonomy split)

## What

`crates/radiobox-orchestrator::Config` has no `Default` impl and the crate has
no shared test-config builder, so every test module that needs one writes out
the full struct literal — currently ~50 lines enumerating every field. There
are now four near-identical copies:

- `crates/radiobox-orchestrator/src/confirmation.rs:216` (`cfg_with_satellite`)
- `crates/radiobox-orchestrator/src/conversation.rs:746` (`test_config`)
- `crates/radiobox-orchestrator/src/whatsapp_inbound.rs:334` (`test_config`)
- `crates/radiobox-orchestrator/src/tts.rs` (`cfg_for`, added 2026-08-02)

Plus a longer tail of integration tests that build one inline (grep
`tts_timeout_secs:` — it appears in ~20 files under `tests/` and `src/`).

## Why it matters

Every new `Config` field breaks all of them at once, and each break is a
mechanical multi-file edit with no behavioural content. That is exactly the
shape the scratch-loop wants to route to the free local implementer, except
the files involved are large enough to be off-limits (see
`.scratch/archive/oversized-source-files/`). It also makes each test
module's *actual* config intent invisible — the one or two fields that matter
are buried in 50 lines of noise.

## Possible directions (not decided)

- `impl Default for Config` + `..Default::default()` at every call site. Cheapest,
  but a `Default` on a production config type invites accidental use in
  non-test code (silent wrong URLs/paths rather than a compile error).
- A `Config::test_default()` behind `#[cfg(test)]` or a `test-support` feature,
  mirroring how `radiobox-common` already gates its test helpers
  (`radiobox-common = { path = "...", features = ["test-support"] }` in
  `[dev-dependencies]`). Keeps it out of production reach.
- A small builder (`TestConfig::new().tts_url(x).build()`) — most readable at
  call sites, most code to maintain.

The `test-support` route looks like the best fit because the precedent already
exists in this workspace, but it needs a decision before dispatch.

## Note

Not a defect — nothing is broken today. This is a maintainability papercut that
crossed the "four copies" threshold. Deferring is a perfectly reasonable triage
outcome; it is filed so the count doesn't keep climbing unnoticed.

## Related

- `.scratch/voice-help/05-tts-timeout-and-error-taxonomy.md` — where it was
  raised, and where the decision to follow existing precedent is recorded
- `.scratch/archive/oversized-source-files/` — the same files are the
  ones too large for the free implementer to edit


## Comments

- 2026-09-21 (Maz, via scratch-loop): decided the `test-support` feature route. Migrate the four in-crate copies first (one commit); the integration-test tail can follow in a second commit if the diff gets large. Loop-able now.
- 2026-09-21 (implementer): done. `Config::test_default()` added behind a new
  `test-support` cargo feature (`#[cfg(any(test, feature = "test-support"))]`),
  which the crate enables on itself as a dev-dependency, exactly like the
  existing `contract-fixtures` feature. It lives in
  `crates/radiobox-orchestrator/src/config/test_default.rs` (a cfg-gated
  submodule of `config.rs`) rather than inline, because inline it pushed
  `config.rs` from 713 to 825 lines and tripped the 800-line source-size gate;
  `config.rs` itself gains only the 3-line `mod test_default;` declaration.
  All **38** hand-written full `Config` literals migrated to
  `Config { <only the overrides that matter>, ..Config::test_default() }` —
  26 in `src/`, 12 in `tests/`. Net **-1531 lines** over 35 files
  (69 insertions / 1600 deletions) plus the new 123-line helper file.
  No assertion, fixture or effective test config changed; the only new test is
  `config::test_default::tests::test_default_is_inert`.
  Evidence: `cargo test -p radiobox-orchestrator` = 1681 passed / 0 failed
  (the diff adds exactly one `#[test]` and removes none);
  `make test-local` EXIT=0 (1868 Rust tests passed, 0 failed);
  `cargo check -p radiobox-orchestrator --lib --bins` (no test cfg, no feature)
  green, while a temporary production-path call to `Config::test_default()`
  fails with `E0599: no associated function ... test_default` — that is the
  compile-time proof the helper is unreachable from production builds.
