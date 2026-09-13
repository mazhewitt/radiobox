# Contract workflow, hooks and CLAUDE.md wiring

Status: done — `make test-contracts` (in `test-local`), the CLAUDE.md contract section and `.claude/hooks/contract-fixtures-guard.sh` all landed with `bbc-episode-topic-and-list` tasks 1.4–1.6; CLAUDE.md links here for the workflow detail (repointed to the archive path); archived 2026-09-13
Reported: 2026-09-12
Reporter: Claude, from mazda's "pick a framework, design a workflow that
gives basic coverage, and the hooks/CLAUDE.md that get it used".

Framework: provider-generated snapshot fixtures (decision and rejected
alternatives in `01-shared-contract-fixtures.md`). This file is the
operating manual for it.

## The three loops

Basic coverage is one directory and three habits. Everything else is
scaffolding to make the habits the default.

```
resolver/tests/contract/routes.contract.test.ts   (writes, via vitest -u)
        │
        ▼
contracts/resolver/<route>/<case>.json           (committed, reviewed in diffs)
        │
        ▼
crates/radiobox-orchestrator/src/resolve/contracts.rs
   contract("play-chosen/tier1-by-pid")  -> serde_json::Value   (wiremock stubs)
   conformance test: every file -> deny_unknown_fields mirror  (drift alarm)
```

### Loop A — the resolver changes a response body

1. Edit the route. `make test-contracts` (below) goes red on the snapshot
   mismatch: that is the contract saying "you changed the wire".
2. If intended: `cd resolver && CI= npx vitest run tests/contract -u`,
   then read the diff of `contracts/resolver/**` in the commit. That diff is
   the review surface for the boundary.
3. `cargo test -p radiobox-orchestrator --lib contracts` now goes red on the
   conformance test if a field was added the orchestrator does not model.
   Add the field to the `resolve::*` type (with `#[serde(default)]` if a
   mixed deploy must tolerate an older resolver), update the mirror, green.
4. A removed or renamed field fails whichever orchestrator test loaded that
   fixture, before anything reaches the VM.

### Loop B — the orchestrator needs a resolver body in a test

1. Never hand-type it. `contract("<route>/<case>")` gives the resolver's
   shape; `.with_field("episode_pid", json!("m000abcd"))` overrides a field
   the fixture carries, `.adding_field(...)` adds one it deliberately lacks,
   `.without_field(...)` removes one. `with_field` panics on an absent key:
   otherwise a stub swapping in its own pid would put back a field the
   resolver had stopped emitting and hide exactly the drift this is for
   (critic finding, 2026-09-13). The base is always what the resolver emits.
2. If no case exists for the situation (e.g. `state/paused-live`), add the
   case to the resolver's contract test *first* (Loop A step 2), so the
   fixture is generated, not imagined. This is the step that would have
   caught `episode_pid` on day one: the generated `play-chosen/tier1-by-pid`
   would have had no such field and the orchestrator test would have been
   red for the right reason.
3. A stub whose exact body does not matter (a `/pause` returning `{}`, a
   Spotify or Hue call) stays inline. The rule is about resolver bodies
   whose fields the code under test reads.

### Loop C — before building on a wire field in an OpenSpec change

1. The first task that reads a resolver field the orchestrator has not
   consumed before starts with the contract case for it (Loop A), and the
   task group that first crosses the boundary ends with `make deploy-vm`
   and a curl of the real endpoint, diffing the live body's key set against
   the fixture (`jq -S 'keys'` on both).
2. Only then does the group after it build on the shape.

## `make test-contracts`

Add to `Makefile`, and call it from `deploy/test-all.sh run_local` right
after the resolver `npm test` (it is the cheapest gate, ~5 s):

```make
test-contracts: ## Resolver-generated contract fixtures: snapshot check on the resolver side, conformance on the orchestrator side.
	@cd resolver && npm run test:contract
	@cargo test -p radiobox-orchestrator --lib contracts
```

`CI=1` lives inside the npm script `test:contract` (`CI=1 vitest run
tests/contract`), and `test:offline` (= `npm test`) calls that script rather
than globbing `tests/contract` itself. That placement matters: a plain
`vitest run` *writes* a missing snapshot and passes, so if any path in the
gate ran the contract tests without `CI=1` first, a deleted or never-generated
fixture would be silently recreated before the guarded run saw it (critic
finding, 2026-09-13, reproduced). With `CI=1` a missing snapshot is a
failure; `-u` is the only way a file appears or changes. A missing fixture
also fails the Rust build outright (`include_str!`).

## Hooks (installed in `.claude/settings.json`, script `.claude/hooks/contract-fixtures-guard.sh`)

One script, three modes (`pre` / `pre-bash` / `post`). It
exits 0 silently while `contracts/resolver/` does not exist, so installing it
ahead of group 1 costs nothing. Hook matchers only filter by tool name, so
the script reads the call from stdin JSON and filters on
`tool_input.file_path` and the proposed `new_string`/`content` itself.

| Mode | Trigger | Effect |
|---|---|---|
| `pre-bash` (matcher `Bash`) | a write operator (`>`, `>>`, `tee`, `sed -i`, `mv`, `cp`, `rm`) followed on the same simple command by the fixture path | **Deny** with the same reason. Mentioning the path (cat, diff, docs) is allowed. A deliberate mutation check addresses the file without the literal path (e.g. `cd contracts && python3 -c "os.remove('resolver/state/idle.json')"`): the intended escape hatch, not a loophole to close. |
| `pre` | `file_path` under `contracts/resolver/` | **Deny** (`hookSpecificOutput.permissionDecision: "deny"` with reason): fixtures are generated; change the route or the resolver test and run `vitest -u`. Hand-editing a fixture is the one action that silently breaks the whole scheme. |
| `post` | `file_path` is a resolver file that shapes an orchestrator-facing body (`src/*Route*.ts`, `playback.ts`, `chosenCandidate.ts`, `mergedSearch.ts`, `types.ts`, `navigation.ts`, `tiers/**`) | **Advisory**, edit kept: "run `make test-contracts`, regenerate deliberately, then update the Rust type if the conformance test goes red". |
| `post` | `file_path` under `crates/radiobox-orchestrator/` and the new content has `set_body_json(json!(` together with a resolver response key (`state`, `episode_pid`, `programme_id`, `candidates`, `episodes`, `stream_url`, `tier`) | **Advisory**, edit kept: "resolver bodies come from `resolve::contracts::contract(...)`; hand-typed JSON here is how the `episode_pid` gap hid for five hours". Not a deny: variations and non-resolver bodies are legitimate. |

Mechanics (checked against the hooks guide 2026-09-12): a `PostToolUse`
hook cannot inject `additionalContext`; the only ways its text reaches the
model are exit code 2 + stderr, or a top-level `decision: "block"`. The
advisories therefore use exit 2 with a message that says the edit stands.
A `PreToolUse` deny uses `permissionDecision` / `permissionDecisionReason`.
`$CLAUDE_PROJECT_DIR` is exported to the command.

Verified by piping fake tool calls through the script with a temporary
`contracts/resolver/` present: inert without the directory; deny on a
fixture path; silent on other pre paths; exit 2 with the reminder on
`resolver/src/playRoute.ts`; exit 2 on an orchestrator edit containing
`set_body_json(json!({ "state": ... }))`; silent on `set_body_json(json!({}))`.

## CLAUDE.md addition (lands with task 1.3, when the helper exists)

Under `## Testing`:

```
### Resolver ↔ orchestrator contract

`contracts/resolver/<route>/<case>.json` is generated by
`resolver/tests/contract/` from the real Fastify handlers and is the only
source of resolver response shapes in orchestrator tests. Never hand-edit
those files and never hand-type a resolver body in `set_body_json`: load it
with `resolve::contracts::contract("<route>/<case>")` and derive variations
with `.with_field(...)`. A missing case is added on the resolver side first
(`cd resolver && npx vitest run tests/contract -u`), then consumed. Changing
a resolver response = regenerate + read the `contracts/` diff + fix the
`resolve::*` type when `cargo test -p radiobox-orchestrator --lib contracts` goes
red. `make test-contracts` runs both sides; it is part of `make test-local`.
```

## `.claude/commands/opsx/apply.md` addition (task 1.4)

Under **Guardrails**:

```
- **Wire shapes are pinned before they are consumed.** A task that first
  reads a resolver field adds the contract case on the resolver side first
  (`resolver/tests/contract`, `vitest -u`), then loads it in the orchestrator
  test; never a hand-typed `set_body_json` for a resolver body.
- **Deploy at the first boundary crossing.** The first task group that
  changes a resolver response ends with `make deploy-vm`, the in-container
  version check, and a curl of the endpoint whose key set is diffed against
  the fixture — not at the end of the change. The VM leg proper stays last.
- Each implementer brief names the test binary and filter
  (`cargo test -p <crate> <filter>`, `npx vitest run <path>`); the full
  crate suite runs once per task group.
```

## Coverage this gives, and what it does not

Covers: every orchestrator-facing response listed in the change (listing
with/without `edition_of`, play live/tier1, play-chosen tier1-by-pid/tier3,
state idle/on-demand/live/paused, candidates, chosen, the three error
envelopes), both directions of field drift, and hand-edit of the fixtures.

Does not cover: request bodies the orchestrator sends (the resolver's route
tests already validate those with real parsers; a `POST` body drift fails as
HTTP 400 on the VM, which is loud), and timing-dependent shapes such as the
two forms of `title` (pinned as two cases, `play-chosen/tier1-by-pid` and
`play-chosen/tier1-by-pid-media-title`, but the *choice* between them is
still an mpv race the fixtures cannot exercise). Neither is worth a
framework.

## Comments

- 2026-09-12 (Claude): hooks installed; Makefile target, CLAUDE.md and
  apply.md text are here verbatim for tasks 1.4–1.6 rather than applied
  now, because they describe a helper and directory that do not exist
  until group 1 lands.
