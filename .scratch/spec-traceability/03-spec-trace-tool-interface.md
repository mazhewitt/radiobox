# `scripts/spec_trace.py` — interface contract

Status: ready-for-human (2026-11-21 — being built in session by `opus-implementer`, unit 1 then unit 2; this file is the contract both units and the `spec-trace` workflow are written against. Not for the scratch loop: it is driven from the main session)
Reported: 2026-11-21
Reporter: mazda

Context: `01-out-trade-adjudication.md` (what the programme must produce) and
`02-workflow-plan.md` (how). This file fixes the tool's commands, file formats
and exit codes. If the implementation has to differ, change this file in the
same commit.

## Layout

- `scripts/spec_trace.py` — CLI entry (`python3 scripts/spec_trace.py <command>`).
- Sibling modules `scripts/spec_trace_*.py` as needed. Every source file stays
  under 800 lines (`scripts/check-source-file-size.sh`).
- Tests: `scripts/tests/test_spec_trace*.py`, stdlib `unittest`, loaded the way
  `scripts/tests/test_eval_compare.py` loads its script. Wired into
  `deploy/test-all.sh` beside the other `python3 -m unittest scripts.tests.*`
  lines so `make test-local` runs them.
- Python 3.12, standard library only.
- `--root <dir>` on every command (default: the repo root, found from the
  script's own location). Tests run against a temporary root with fixture
  specs, never the real tree.
- Data: `traceability/ledger.tsv`, `traceability/baseline.txt` under the root.

## Parsing `openspec/specs/<capability>/spec.md`

- Capability = the directory name.
- `### Requirement: <name>` opens a requirement; its prose runs to the first
  `#### Scenario:` or the next heading of level 3 or higher.
- `#### Scenario: <name>` opens a scenario; its text runs from that heading
  line to the next heading of any level (exclusive).
- Headings inside fenced code blocks (``` or ~~~) are not headings.
- **Scenario ID** = `<capability>/<slug>`; slug = the name lowercased, every
  run of characters outside `[a-z0-9]` replaced by `-`, leading and trailing
  `-` stripped.
- **Scenario hash** = first 12 hex characters of SHA-256 over the scenario
  text after normalising: strip trailing whitespace on each line, collapse
  runs of blank lines to one, strip leading and trailing blank lines.
- Two scenarios in one capability with the same slug is an error: every
  command that parses specs exits 2 and names both line numbers.

## Ledger: `traceability/ledger.tsv`

Tab-separated, one header line, rows sorted by (`scenario_id`, `proof`), LF
line endings, written atomically.

| Column | Values |
|---|---|
| `scenario_id` | `<capability>/<slug>` |
| `proof` | `test:<repo-relative file>::<test name>`, or `test:<file>::` for a file-level proof, or `verify-pi:<check>`, or `manual:<slug>` |
| `status` | `claimed` or `verified` |
| `method` | `critic`, `mutation` or `human` when verified; `-` when claimed |
| `by` | free text without tabs, e.g. `haiku`, `sonnet`, `claude`, `maz` |
| `date` | `YYYY-MM-DD` |
| `hash` | scenario hash when the row was written or last promoted |

(`scenario_id`, `proof`) is unique.

## Tags in test files

One comment line, in the file's own comment syntax:

```
// spec: live-radio/play-a-station-for-live-listening-happy-path     (.rs, .ts, .js)
# spec: live-radio/play-a-station-for-live-listening-happy-path      (.py, .sh, .bash, .yml)
```

Recognised by `^\s*(//|#)\s*spec:\s*([a-z0-9-]+/[a-z0-9-]+)\s*$`. Other
comments that start `spec:` (there are some in the Rust code already) do not
match and are ignored.

Tag scan walks the root for `.rs .ts .js .py .sh .bash .yml` files, skipping
`.git .jj target node_modules .venv venv dist build __pycache__ .scratch
openspec traceability` and any directory named in `--exclude`. It uses a plain
directory walk, not `git ls-files`, so it behaves the same in a secondary jj
workspace.

## Commands

Exit codes everywhere: 0 success, 1 the check failed (validation errors, gate
red, rejected rows), 2 bad input or unparseable specs.

### `list`

`list [--capability C]... [--ids ID,ID,...] [--chunk N --size K]`

JSON to stdout:

```json
{
  "scenarios": [
    {"id": "...", "capability": "...", "requirement": "...", "name": "...",
     "text": "...", "hash": "...", "line": 123}
  ],
  "requirements": {"<capability>/<requirement name>": "<requirement prose>"}
}
```

`--chunk N --size K` needs exactly one `--capability` and selects that chunk
(see `chunks`). `requirements` holds only the requirements of the listed
scenarios.

### `chunks`

`chunks [--capability C]... [--size K]` (default 25)

JSON array of `{"capability", "chunk", "size", "scenario_ids"}`. Chunks never
cross capabilities. Within a capability, whole requirements are packed in
document order until adding the next would exceed K; a requirement with more
than K scenarios is split every K. `chunk` is 1-based per capability. The
result is deterministic for a given tree.

### `scan`

`scan [--json] [--gate] [--update-baseline [--accept-new]]`

Reports, per capability and in total:

- scenarios, and how many are **verified** (at least one verified row whose
  hash is current), **claimed** (at least one row, none verified-and-current),
  **unlinked** (no row)
- **suspect** rows: ledger hash differs from the scenario's current hash
- **dangling tags**: a tag whose scenario ID does not exist
- **orphan rows**: a ledger row whose scenario does not exist, or a `test:`
  row whose file is missing or carries no tag for that scenario
- **untracked tags**: a tag with no ledger row for that scenario and file

`--gate` exits 1 when any of these hold, printing each offender:

- an unlinked scenario that is not in `traceability/baseline.txt`
- a baseline entry that is linked, or whose scenario no longer exists
- any suspect row, dangling tag, orphan row or untracked tag

`baseline.txt` is one scenario ID per line, sorted, `#` comments allowed.
`--update-baseline` rewrites it to the current unlinked set, but refuses
(exit 1, listing them) to ADD an ID that was not already there unless
`--accept-new` is given. Removing entries never needs a flag.

A missing ledger or baseline is treated as empty.

### `add`

`add --proof P --status claimed|verified [--method M] --by B [--date D] ID...`

Adds or replaces ledger rows for non-test proofs (`verify-pi:` and `manual:`
only). The hash is the scenario's current hash. Unknown ID exits 2.

### `promote`

`promote --method critic|mutation|human --by B [--date D] (ID... | --from audit.json)`

Sets matching rows to `verified`, records method, by and date, and refreshes
the hash to the current scenario hash (this is also how a suspect row is
re-confirmed). With IDs, every row of each scenario is promoted, or only one
with `--proof P`. With `--from`, promotes the rows of every scenario whose
audit row has `"confirmed": true`. A scenario with no ledger row is an error
(exit 1, listed) and nothing is written.

### `validate-rows` (unit 2)

`validate-rows --stage link|audit|classify|verdicts --capability C --chunk N [--size K] [--links F] [--audit F] [--classify F] <file>`

Checks a run file. Prints every problem to stderr, one per line, in a form an
agent can act on; exits 1 if there are any. All cited files must exist under
the root. Unknown keys are allowed; the keys below are required as stated.
Every file has top-level `capability` and `chunk` matching the flags, and
`rows`.

**link** — exactly one row per scenario in the chunk, no other IDs:

```json
{"scenario_id": "...", "verdict": "linked|partial|none|contradicts",
 "tests": [{"file": "...", "test_name": "...", "line": 0}],
 "reason": "...", "unproven": "..."}
```

`tests` is non-empty unless the verdict is `none`, when it must be empty.
`test_name` may be `""` for a file-level proof. `unproven` is required and
non-empty for `partial`. `reason` is always non-empty.

**audit** (needs `--links`) — rows only for scenarios the links file marks
`linked`:

```json
{"scenario_id": "...", "confirmed": true,
 "revised_verdict": "partial|none|contradicts", "reason": "...", "unproven": "..."}
```

`revised_verdict` is required when `confirmed` is false.

**classify** (needs `--links`, takes `--audit`) — exactly one row per scenario
that is not `linked` in the links file, plus every scenario the audit file
marks `"confirmed": false`:

```json
{"scenario_id": "...",
 "class": "test-gap|out-trade|in-flight|offline-unverifiable",
 "grade": "major|minor", "code": [{"file": "...", "line": 0}], "reason": "...",
 "spec_says": "...", "code_does": "...", "change": "...",
 "test_surface": "...", "unproven": "..."}
```

`spec_says` and `code_does` are required for `out-trade`. `change` is required
for `in-flight` and must be a directory under `openspec/changes/` (not
`archive`). `test_surface` is required for `test-gap`. `code` is non-empty for
`test-gap` and `out-trade`.

**verdicts** (needs `--classify`) — exactly one row per `out-trade` row:

```json
{"scenario_id": "...", "verdict": "defect|spec-wrong|unsure",
 "grade": "major|minor",
 "evidence": [{"kind": "history|intent|code|prod|archive-damage", "ref": "...", "note": "..."}],
 "reasoning": "...",
 "defect_summary": "...", "proposed_spec_text": "...", "question": "...",
 "refutation": {"stance": "agrees|disagrees", "confident": true, "argument": "..."}}
```

`evidence` is non-empty for `defect` and `spec-wrong`. `defect_summary` is
required for `defect`; `proposed_spec_text` (the corrected scenario, full
text from its heading) for `spec-wrong`; `question` for `unsure`. `refutation`
is optional.

### `apply` (unit 2)

`apply --by B [--date D] [--dry-run] [--audit <audit.json>] <links.json>`

Exactly one links file per invocation (changed 2026-11-21; was `<links.json>...`).
With `--audit`, a `linked` row whose scenario the audit file marks
`"confirmed": false` is skipped, not applied, and counted in the summary as
`"skipped_audit_rejected": n`.

For every other `linked` row, for every entry in `tests`:

1. Find the test's declaration in the file by name:
   - Rust `fn <name>(` · Python `def <name>(`
   - TypeScript/JavaScript `it(` / `test(` (with optional `.only`-style
     suffix) whose first string argument equals `<name>`
   - shell `<name>()` or `function <name>`
   - `test_name` `""`: file-level; the tag goes after the shebang and the
     leading comment block
2. If several declarations match, take the one nearest `line`. If none match,
   reject the row.
3. Insert the tag line above the declaration and above any attribute or
   decorator lines directly over it (`#[...]`, `@...`), at the declaration's
   indentation. Other tags already there stay.
4. Add the ledger row as `claimed`, method `-`, with the current scenario
   hash.

Idempotent: a tag already in place is not added again; an existing ledger row
is left exactly as it is (a `verified` row is never downgraded). Rows with
other verdicts are ignored. Prints a JSON summary
`{"applied": n, "already": n, "skipped_audit_rejected": n, "rejected": [{"scenario_id", "file", "test_name", "why"}]}`
and exits 1 if anything was rejected (everything else is still applied).
`--dry-run` changes nothing and prints the same summary.

## Comments

- 2026-11-21 (unit 1 implementer) — choices where the contract was silent:
  - `chunks` `size` field is K (the requested chunk size, so it can be passed
    back as `--size`), not the number of IDs in the chunk.
  - An oversize requirement is flushed into its own chunks of K (last piece
    smaller); no split piece shares a chunk with a neighbouring requirement.
    Requirements with no scenarios are skipped.
  - A scenario before any `### Requirement:` gets `requirement: ""` and is
    chunked as its own pseudo-requirement; it never appears in `requirements`.
  - Scenario `text` in `list` is the normalised text (what the hash covers).
    Requirement prose is the normalised lines after the heading.
  - `--exclude DIR` (repeatable) exists on `scan` only.
  - `scan --update-baseline` rewrites `baseline.txt` as bare sorted IDs;
    `#` comments in it are not preserved.
  - `add --status verified` needs `--method critic|mutation|human`;
    `--status claimed` rejects any method but `-`. Both exit 2.
  - `promote` with an ID that is not a scenario exits 2 (like `add`); an
    existing scenario with no matching row exits 1, nothing written.
    `--from` reads `rows[].scenario_id`/`confirmed` from the audit file.
  - `--gate` prints offenders to stderr as `gate: <category>: <details>`;
    categories are `unlinked_not_in_baseline`, `baseline_linked`,
    `baseline_missing`, `suspect`, `dangling_tags`, `orphan_rows`,
    `untracked_tags` (also the keys of `scan --json`).
  - A suspect `test:` row is reported as suspect AND, if its tag is gone, as
    an orphan; a dangling tag is not also reported as untracked.
- 2026-11-21 (unit 2 implementer) — choices where the contract was silent:
  - `chunk_ids` moved from `spec_trace.py` to `spec_trace_core.py` (still
    importable from `spec_trace`) so the sibling modules can share it.
  - `validate-rows` problem lines are `<file>: row <n> (<scenario_id>): <field>: <problem>`
    (`row <n>` alone when the id is missing; `file:` for top-level keys;
    `scenario <id>: scenario_id: missing: ...` for a missing row). OK line:
    `OK: <file> is a valid <stage> file for <cap> chunk <n>`.
  - Required beyond what the contract spelt out (all in the workflow
    prompts): `reason` on audit and classify rows, `reasoning` on verdicts,
    `grade` on classify and verdicts, `evidence[].ref` non-empty,
    `refutation.confident` boolean and `refutation.argument` non-empty.
    `revised_verdict`, if present on a confirmed row, must still be a valid
    enum. Cited paths must be relative without `..`.
  - `--links`/`--audit`/`--classify` reference files are only read for their
    IDs; an unreadable one exits 2. A row in an audit file that is not in
    the links file's `linked` set is `unexpected` (the audit stage has no
    `missing`).
  - `apply` counts per test entry: `applied` if it inserted a tag or added a
    ledger row, `already` if both were already there. An unknown scenario
    is one rejection per test entry. A `linked` row with no tests is one
    rejection. `.yml` takes only file-level proofs; other extensions are
    rejected. File-mode bits are kept on rewrite.
  - `apply` resolves every declaration against the file as it was read and
    inserts bottom-up. Several new tags on one declaration land in links-file
    order, above any tags already there.
  - TS/JS: also matches prettier's wrapped form `it(` at end of line with
    the title string on the next non-blank line.
  - Known limits: a multi-line Python decorator (`@pytest.mark.parametrize(`
    spanning lines) or a multi-line Rust attribute is not skipped whole; the
    tag lands between its closing line and the `def`/`fn`. That is still
    valid code and re-applying it is idempotent, but it sits mid-decorator.
    Test titles built from template expressions or concatenation are not
    found (rejected).
