# Tasks

## 1. Implementation

- [x] 1.1 Remove `needs_apply` dedupe and the `last_eq_profile` cache; apply
      EQ unconditionally on every play (TDD: failing regression test first —
      `a10_eq_is_reapplied_on_every_play_even_when_profile_is_unchanged`,
      red then green)
- [x] 1.2 Update stale doc comments in `eq.rs` / `server.rs` that described
      the dedupe
- [x] 1.3 `cargo test -p radiobox-orchestrator` + `make test-local` green

## 2. Spec

- [x] 2.1 Delta for `content-aware-eq`: replace the dedupe requirement with
      apply-on-every-play; update best-effort and HTTP-API requirements
- [x] 2.2 Sync delta into `openspec/specs/content-aware-eq/spec.md`
