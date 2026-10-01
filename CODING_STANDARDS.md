# Coding standards

Read during **review**, not implementation: by the `adversarial-critic` agent, the scratch-loop critic lenses, and the `code-review` skill's Standards axis. Implementers are not expected to load it; reviewers enforce it.

## How to apply

- **Hard** rules: a breach is a `major` finding. Cite the rule's heading.
- **Judgement** rules: a breach is a `minor` finding, never a blocker on its own.
- Skip anything a tool already enforces (see *Mechanically enforced*). Formatting and naming are never findings while no formatter is wired.
- Where this file is silent, the baseline guide for the language decides. Where they disagree, this file wins.
- A mechanical rule found here repeatedly is a candidate for a check, not a longer file. The `retro` skill proposes moving it.

## Mechanically enforced (do not review by hand)

| What | Where |
| --- | --- |
| Rust compiles, tests pass (`tts/` too) | `deploy/test-all.sh local` |
| TypeScript `strict` typecheck | `resolver` `npm run build` in the gate |
| Resolver ↔ orchestrator response shapes | `contracts/` + `.claude/hooks/contract-fixtures-guard.sh` + `make test-contracts` |
| 800-line source-file tripwire | `scripts/check-source-file-size.sh` |
| No browser profiles or session state tracked | `scripts/check_no_session_artifacts.sh` |
| One Quadlet source of truth | `scripts/check_single_quadlet_source.sh` |
| New `satellite/src/*.py` listed in `py-modules` | satellite guard test |

**Not yet wired:** `cargo clippy`, `cargo fmt --check`, ESLint, Ruff, ShellCheck, ansible-lint. CI runs only the level-4 e2e. Rules below that a linter could catch carry the lint name so they can move out of this file when the linter lands.

## Baseline guides

- **Rust:** [Rust API Guidelines checklist](https://rust-lang.github.io/api-guidelines/checklist.html), [Rust Style Guide](https://doc.rust-lang.org/stable/style-guide/), [Clippy lints](https://rust-lang.github.io/rust-clippy/master/index.html) (default set; `pedantic` as advice only), [Tokio shared state](https://tokio.rs/tokio/tutorial/shared-state).
- **TypeScript:** [Google TypeScript Style Guide](https://google.github.io/styleguide/tsguide.html), [typescript-eslint `strict-type-checked`](https://typescript-eslint.io/users/configs/) as advice, [Playwright best practices](https://playwright.dev/docs/best-practices).
- **Python:** [PEP 8](https://peps.python.org/pep-0008/), [Google Python Style Guide](https://google.github.io/styleguide/pyguide.html), [Ruff default rules](https://docs.astral.sh/ruff/rules/) as advice.
- **Shell / Ansible:** [Google Shell Style Guide](https://google.github.io/styleguide/shellguide.html), [ansible-lint default profile](https://ansible.readthedocs.io/projects/lint/rules/).

## Cross-cutting

These come from this repo's incident history and outrank the baseline guides.

### Hard: never report success on failure
A span, health status, HTTP status or return value mirrors the real outcome. A failure dispatched across a thread or task boundary must still surface as an error at the boundary that reports it. An upstream 404, timeout or parse failure is never returned as a valid empty or partial result.

### Hard: health checks exercise the work path
A health or readiness probe must fail when the thing it fronts cannot do its job (alive-but-dead). A probe that only proves the process is up is a finding when it gates restarts or deploy verification.

### Hard: every external call has a bounded wait
Network, LLM, subprocess and device calls carry an explicit timeout. A new or changed budget states what it was measured on; Pi timings do not transfer from the VM or laptop.

### Hard: LLM output is untrusted input
Free-form JSON from a model is fence-stripped and validated before use. The invalid/timeout path is explicit and recorded on the span (`llm_invalid`, fallback taken), never a silent default such as the first candidate. Prompts must not contain a verbatim example answer the model can copy.

### Hard: `turn_id` survives every hop
Code on a voice-turn path carries `turn_id` across thread, task and process hops into its spans and logs. `contextvars` and tracing spans do not cross `threading.Thread` or `tokio::spawn` on their own; pass it explicitly.

### Hard: browser automation uses the accessibility tree
Locate by ARIA role, label or text (`getByRole`, `getByLabel`), never CSS selectors or XPath.

### Hard: deploy changes keep one source of truth
Quadlets change in `deploy/ansible/roles/quadlet_install/templates/*.j2`. A new host directory for a `Volume=` needs an Ansible `file` task, because rootful Podman won't create it. A new environment variable lands in `.env.example` and the Ansible template, and its default preserves current behaviour.

### Judgement: simplest content tier
Prefer RSS over API over browser. A browser path for content that an RSS feed or API serves needs a stated reason.

### Judgement: crate placement follows the dependency tree
A heavy dependency added to `common` recompiles everything. New code goes in the narrowest crate that can hold it.

## Tests

This is the reviewer's highest-value section: past runs shipped green tests that asserted the wrong thing.

### Hard: a new test fails with the change reverted
Name the branch it covers. A test double that returns the happy value whatever its input cannot see the defect; the double must be able to observe the behaviour under test.

### Hard: no wall-clock synchronisation
No `sleep`, `waitForTimeout` or fixed delays to wait for an effect. Use `tokio::time::pause`, fake timers, web-first assertions, or poll with a deadline. Timing-based tests collide under load in `make test-local`. For spans, wait on the asserted span itself with `radiobox_common::span::test_capture_until_stage`, never on an earlier proxy event.

### Hard: shell test stubs are exported functions
Under `deploy/_lib/tests` and `scripts/tests`, stub commands as exported bash functions, not freshly written temp executables, because macOS stalls the first exec of a new binary.

### Judgement: highest offline surface
Test at the highest surface that stays offline (level-4 e2e, Fastify `inject`, satellite unit), per `TEST_STRATEGY.md`. Capture BBC feed fixtures from the VM's UK exit; feed size is geo-dependent.

## Rust

### Hard: no panics on runtime input
No `.unwrap()` or `.expect()` in non-test code on values derived from I/O, config, network or user input (`clippy::unwrap_used`). `.expect()` is allowed only for an invariant, and its message states the invariant.

### Hard: no blocking inside async
No `std::fs`, `std::thread::sleep`, `reqwest::blocking` or long CPU work in an `async fn`; use `tokio::fs`, `tokio::time` or `spawn_blocking`. Never hold a `std::sync::Mutex` guard across `.await` (`clippy::await_holding_lock`).

### Hard: spawned tasks are owned
A `tokio::spawn` either keeps its `JoinHandle` or is deliberately detached with a comment saying why. Errors inside a detached task are logged with context, not dropped.

### Judgement: error types by layer
`thiserror` enums in library crates (`common`, `voice`); `anyhow` with `.context(...)` at binary and orchestration edges. Keep the source error; don't stringify it early.

### Judgement: make illegal states unrepresentable
Prefer enums and newtypes over strings and bools for domain state. Match domain enums exhaustively, without `_`, so a new variant breaks the build.

### Judgement: structured tracing
Use fields (`turn_id = %id`) rather than values formatted into the message. Use `#[instrument(skip(...))]` for large arguments.

## TypeScript (resolver)

### Hard: validate external data at the edge
No `any`, non-null `!` or `as` casts on HTTP bodies, page content, environment or third-party JSON. Parse at the edge (Fastify schema or a parse function) and work with the parsed type afterwards (`no-explicit-any`, `no-unsafe-*`).

### Hard: no floating promises
Every promise is awaited, returned, or explicitly `void`-ed with a `.catch` (`no-floating-promises`).

### Hard: browser resources are released
Every Playwright context and page is closed in `finally`, or by a scoped helper that guarantees it, including on the error path.

### Judgement: explicit status mapping
Route handlers declare a response schema and map each failure to a deliberate status code and error body.

### Judgement: module shape
ES modules, named exports, no default exports (Google TS guide).

## Python (satellite, tools/turn_audit, deploy/_lib)

### Hard: no silent exception swallowing
No bare `except:` and no `except Exception: pass`. Audio and wake threads log the failure and surface it to health; a dead worker thread must not leave a healthy-looking process.

### Hard: real-time paths stay real-time
No blocking I/O, network or unbounded queues in an audio capture callback. Use bounded queues with a stated drop policy.

### Hard: subprocesses are bounded and observable
`subprocess` calls take a list argv, a `timeout=`, and capture or log stderr. An exit code is checked or deliberately ignored with a comment.

### Judgement: typed public surface
Type hints on public functions; `dataclass` for structured records rather than dicts.

## Shell and Ansible

### Hard: strict mode and honest exit codes
Scripts start with `set -euo pipefail`. Expansions are quoted. A pipeline whose exit code matters must not be masked by `| tail` or a trailing `echo`.

### Hard: idempotent tasks
`command`/`shell` tasks declare `changed_when`, `creates` or `removes`. Templates are the source of truth; never edit rendered output on a host.

### Judgement: per-host differences live in inventory
Pi vs VM vs Mac Studio differences go in `host_vars`/`group_vars`, not hostname conditionals in tasks.
