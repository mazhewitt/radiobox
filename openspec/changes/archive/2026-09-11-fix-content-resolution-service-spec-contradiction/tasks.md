## 1. Delta specs (repo, spec-only)

- [x] 1.1 Write `specs/content-resolution-service/spec.md` delta: REMOVE
      "Resolver exposes a single content-resolution endpoint"; ADD "Resolver
      exposes candidate listing and chosen-candidate resolution as the
      canonical resolution surface"; MODIFY "Orchestrator delegates all
      content resolution to the resolver"; MODIFY "Resolver `/resolve` is a
      debug-only side door" — verify every scenario is satisfiable against
      the current `resolver/src/*Route*.ts` route table and
      `crates/radiobox-orchestrator/src/resolve/*.rs`
- [x] 1.2 Write `specs/content-resolution/spec.md` delta: MODIFY
      "Orchestrator delegates all content resolution to the resolver" with
      the same surface; verify the title matches the main spec exactly

## 2. Validation

- [x] 2.1 `openspec validate fix-content-resolution-service-spec-contradiction --strict`
      passes with zero warnings
- [x] 2.2 Grep check: after a dry archive (`openspec archive … --dry-run` if
      supported, else eyeball the delta), no requirement in either spec still
      says `/resolve` is "the canonical orchestrator-facing entry point" or
      the orchestrator's "only job" is to post `content_ref` to it

## 3. Close out (repo)

- [x] 3.1 `/opsx:archive fix-content-resolution-service-spec-contradiction`;
      diff `openspec/specs/content-resolution-service/spec.md` and
      `openspec/specs/content-resolution/spec.md` to confirm the merge
- [x] 3.2 Delete
      `.scratch/architecture-debt-survey/12-content-resolution-spec-contradiction.md`;
      mark item 12 DONE in `.scratch/architecture-debt-survey/SURVEY.md`
      with a one-line residual note for the `kind` enum drift in the
      playback-API requirement
- [x] 3.3 Update `.scratch/bbc-episode-navigation/README.md` (cross-check
      section + issue table) and `01-heard-aware-play.md` Status line:
      prerequisite landed, 01 is promotable
- [ ] 3.4 Commit as one spec-only change (no code files in the diff)
