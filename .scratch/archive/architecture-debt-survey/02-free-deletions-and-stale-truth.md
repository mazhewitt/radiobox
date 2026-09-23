# Free deletions: dead modules, stale spike, and a "source of truth" that isn't

Status: done (Unit A implemented 2026-08-31; Unit B implemented 2026-09-13 via `openspec/changes/archive/2026-09-13-remove-stale-satellite-quadlets/` — directory deleted, README and both specs repointed, `scripts/check_single_quadlet_source.sh` tripwire in `make test-local`)
Reported: 2026-08-30
Reporter: architecture-debt survey (Claude, improve-codebase-architecture skill)
Triaged: 2026-08-31 (every claim re-verified against the tree; 3 falsified, 1 re-scoped)
Severity: high signal-to-effort — the surviving items pass the deletion test (removing them removes complexity without it reappearing anywhere)

## Triage summary

Re-verified all 12 claims. Nine hold, three do not. The three dead ones are
recorded under "Rejected" below rather than silently dropped, so a later survey
doesn't re-report them.

Work splits into two units because one of them touches normative specs:

- **Unit A — pure deletions, no spec impact.** Items 2, 3, 4a, 4c, 4d, 4e.
  Mechanical, and intended as **one commit, not one-sub-item-per-iteration** —
  the items share a single test surface (`make test-local`: cargo build
  --workspace + `npm run test:offline`) whose whole job is proving nothing
  referenced them. Splitting them across iterations pays that build cost six
  times for no extra signal. Item 4f is explicitly excluded (see below).
  **This is the remaining scope of this issue.**
- **Unit B — the stale quadlets directory (item 1).** ✅ **PROMOTED 2026-08-31**
  to `openspec/changes/archive/2026-09-13-remove-stale-satellite-quadlets/` — two *normative* specs
  named the doomed path, one in a `SHALL` requirement, so it needed spec deltas.
  See item 1 below for what carried over.

Note on promotion mechanics: `issue-tracker.md` says promoting deletes the
`.scratch/<slug>/` directory. Not done here — the directory holds sibling issues
03–11 and this file still owns Unit A. The file stays; SURVEY.md records the
promotion.

---

## 1. `deploy/satellite/quadlets/` — PROMOTED, not in scope here

✅ **DONE 2026-09-13** — `openspec/changes/archive/2026-09-13-remove-stale-satellite-quadlets/`
(created 2026-08-31, implemented and archived 2026-09-13): the six files are
gone, `deploy/satellite/README.md` names the templates as the only source,
both spec references are repointed, and `make test-local` now fails on any
tracked Quadlet unit outside `quadlet_install/templates/`. The 1.1 gate was
re-run at implementation time: still no stale-only directive.

➡️ Was `openspec/changes/archive/2026-09-13-remove-stale-satellite-quadlets/` (created
2026-08-31). Do not action it from this file; the OpenSpec change owns it,
including the two spec deltas and a `make test-local` tripwire against a second
Quadlet source tree reappearing.

One finding from writing that change is worth recording here because it settles
the only real risk: comparing full `Key=Value` lines in each stale file against
its template shows **no stale-only directive exists** — every difference is a
dead `__*_IMAGE_TAG__` placeholder, a variabilised path, or a template superset.
The drift is entirely one-directional, so the deletion cannot regress a deployed
unit. Details in that change's `design.md` Decision 2.

The original triage finding is kept below for provenance.

<details>
<summary>Original verified finding (superseded by the OpenSpec change)</summary>

**VERIFIED — and the blast radius is larger than first reported.**

The directory still holds 6 `.container` files, every one opening with
`# Source of truth: deploy/satellite/quadlets/<name>.container`. Nothing in
Ansible or the Makefile reads the directory. `design/DESIGN.md:289` correctly
records that `deploy/ansible/roles/quadlet_install/templates/*.j2` became
canonical at Slice 5. Drift is substantial: `radiobox-wakeword.container` is
missing the whole PipeWire cutover, the wake-clips spool mount, and the
self-healing watchdog block, and still uses dead `__WAKEWORD_IMAGE_TAG__` sed
placeholders. This is the landmine already recorded in CLAUDE.md and in memory
(`quadlet-source-of-truth-landmine`) — edit the "source of truth", ship nothing.

New in triage — three referrers must be corrected, not just the README:

- `deploy/satellite/README.md:84` — the paragraph contradicts *itself*: "Quadlet
  sources under `deploy/satellite/quadlets/` remain the behavioral source of
  truth. The Ansible `quadlet_install` role renders them from Jinja2 templates
  in `deploy/ansible/roles/quadlet_install/templates/`." Both halves cannot be
  true. Followed by a 6-item list of the doomed files.
- `openspec/specs/container-self-healing/spec.md:152` — names
  `deploy/satellite/quadlets/*.container` as "source-of-truth".
- `openspec/specs/resolver-packaging/spec.md:216` — a **SHALL** requirement:
  "The resolver Quadlet (`deploy/satellite/quadlets/radiobox-resolver.container`)
  SHALL declare `AddDevice=/dev/snd`…". The requirement is still true of the
  deployed unit; only the path is wrong. Repoint at the `.j2` template.

**Direction:** OpenSpec change. Delete the directory; rewrite the README
§Quadlets paragraph; repoint both spec references at
`deploy/ansible/roles/quadlet_install/templates/`. Deltas needed for the two
specs — the resolver-packaging one is a `SHALL` and cannot be edited in place
without one.

</details>

## 2. `crates/radiobox-orchestrator/src/voice_bridge.rs` — 205 lines fully dead

**VERIFIED.** Only live reference in the repo is `pub mod voice_bridge;` at
`lib.rs:28`; `main.rs` uses `client::OrchestratorClient` instead. 12 of its 20
`ResolvedPlayable` arms are `bail!(…)` — a third dispatch demux that must be
edited every time a command variant is added, purely to add another `bail!`
(see issue 04).

One caller-count consequence worth knowing before item 4b: `voice_bridge.rs:31`
and `:41` are 2 of the 5 call sites of `resolve::play`. Three remain after
deletion (`http/playback/mod.rs:50`, `playback_ops/resume.rs:118` and `:147`),
so `play` stays live.

Also drops a now-false comment at
`tests/fixtures/level4/set-a-timer-for-10-minutes.snapshot.toml:5`
("voice_bridge::run surfaces that as an error") — fix or drop the line.

**Direction:** delete module + the `lib.rs` line + the stale fixture comment.

## 3. `crates/radiobox-voice/spike/router_race` — archived spike still in the workspace

**VERIFIED.** `Cargo.toml:12` still lists it as a workspace member (976-line
`main.rs`), while the owning change is archived
(`openspec/changes/archive/2026-05-09-utility-domains-spike`). The workspace
comment itself says to remove it at archive time. Compiles on every
`cargo build --workspace`.

Triage additions — two attached loose ends:

- The `clap` / `chrono` / `gethostname` dev-deps at
  `crates/radiobox-voice/Cargo.toml:22-26` are labelled "Spike-only — removed
  when the spike is archived" but are used by `examples/prompt_growth_smoke.rs`,
  **not** by `router_race` (which vendors its own copies in its standalone
  `Cargo.toml`). Verified 2026-08-31: no other example uses any of the three —
  `bench_nvfp4.rs` and `probe_utterances.rs` use none.

  **DECISION (2026-08-31): keep the example and all three dev-deps; fix only the
  comment.** The example is broken as it stands — its header says the
  audio-multimodal shape it exercises "was removed from the production code
  path" and it "will fail against the current Pi/UTM Gemma quant" — which argues
  for deletion. But the same header then says "Kept as the corpus-runner
  skeleton; convert to text-only (transcript from manifest) before re-running."
  That is a deliberate, recorded intent to retain, and this issue's mandate is
  free deletions, not overriding someone's stated plan. So: rewrite the Cargo
  comment to say the three deps support `examples/prompt_growth_smoke.rs` (the
  retained corpus-runner skeleton) and drop the now-false "removed when the
  spike is archived" clause. Re-examining whether the skeleton has earned its
  keep is a separate call for a human.
- `sounds/manifest-utility.toml:9` names the spike runner in a comment. The
  manifest itself is "kept in the repo regardless of spike outcome (per
  tasks.md §1.4)" — keep the file, fix the comment.

**Direction:** remove workspace member + directory; fix the manifest comment;
decide on `prompt_growth_smoke.rs` + its dev-deps.

## 4. Smaller items — triaged individually

### 4a. Resolver unused exports — PARTIALLY VERIFIED, one must be kept

Each has exactly one occurrence repo-wide (its own `export function` line), so
all three are genuinely uncalled:

- `resolver/src/span.ts:20` `currentOrigin` — **delete.**
- `resolver/src/tiers/tier2MediaSelector.ts:138` `liveShimUrl` — **delete.**
  Overlaps issue 08 §live-shim URLs, which proposes consolidating four
  duplicate live-shim URL builders; removing the dead fourth is a prerequisite,
  not a conflict. Cross-reference the commit there.
- `resolver/src/vpn.ts:81` `clearVpnCache` — **KEEP.** Uncalled today, but two
  live `.scratch` issues plan to use it for test isolation
  (`bbc-vpn-uk-exit-blocked/02-vpn-block-invisible.md:89` and
  `03-degraded-mode-global-content.md:228`, both of which say "already exists
  for test isolation"). Deleting it is pure churn against work already queued.

### 4b. `resolve/legacy.rs` — CLAIM WRONG, re-scoped

The original said "119 lines, no tests — wraps the old `/resolve` endpoint; run
the deletion test." The deletion test fails: the file exports **two**
functions and one of them is on the live playback path.

- `legacy::play` (`/play`, lines 68–119) is **live** — `http/playback/mod.rs:50`
  and `playback_ops/resume.rs:118`, `:147`. Not deletable.
- `legacy::resolve` (`/resolve`, lines 11–66) has **no callers.** Every
  `resolve::resolve(command)` hit in the orchestrator is the unrelated 1-arg
  synchronous `radiobox_voice::resolve::resolve` (imported at
  `skills/llm_fallthrough.rs:32`), not this 3-arg async one. Easy to misread —
  the survey did.

`ResolveResponse` (`envelopes.rs:31`) is shared with `candidates.rs:92`, so it
stays either way.

**Direction:** delete the `resolve` fn only; narrow `resolve/mod.rs:25` from
`pub use legacy::{play, resolve};` to `pub use legacy::play;`. Then rename
`legacy.rs` → `play.rs`: once the genuinely-legacy half is gone, "legacy" is an
actively misleading name for the live `/play` wrapper.

### 4c. `resolver/src/browser.ts:111-112` — VERIFIED

`markBrowserCrashed` has two identical `console.error(\`[resolver] ${reason}\`)`
lines. Every browser crash logs twice, double-counting in Loki. One-line fix,
real observability payoff.

### 4d. `resolver/src/index.ts` canary comment — VERIFIED (line drift)

Still present, but at **line 299**, not 311: `// 8.6 deploy canary: no-op source
change to validate image rebuild/reload path.` Line 311 is now a legitimate
comment about the `/programmes` A-Z index — don't delete that one.

### 4e. Duplicate `tier2MediaSelector` test files — VERIFIED

`resolver/tests/unit/tier2MediaSelector.test.ts` (3445 B, untouched since
Jun 11) vs `resolver/tests/tiers/tier2MediaSelector.test.ts` (8978 B, Aug 8).
Overlapping cases, both run by `npm run test:offline`. Merge into the newer
`tests/tiers/` one, keeping any case unique to `unit/`. Overlaps issue 08.

### 4f. `skills/spotify/search.rs` dead_code — VERIFIED, wrong path, LOW value

Path in the original is wrong: the file is
`crates/radiobox-orchestrator/src/spotify/search.rs` (no `skills/`). The 10
`#[allow(dead_code)]` attributes are real (lines 33, 38, 44, 52, 55, 63, 66, 75,
83, 88), all on Spotify API deserialisation structs.

Judgement: **lowest priority, arguably leave alone.** These fields document the
upstream response shape; narrowing them is a wider-than-it-looks change against
an API we don't control, and buys nothing but a shorter file. Do it only if
someone is already in that file. Not part of Unit A.

---

## Rejected in triage (verified NOT actionable — do not re-report)

- **`deploy/ansible/migrate_legacy_env.py` is not dead.** The original said
  "nothing in Makefile/playbooks references it". True, but it is a documented
  *operator* entry point: `deploy/ansible/SOPS.md:35` instructs
  `python3 deploy/ansible/migrate_legacy_env.py --env-file resolver/.env`. The
  13-line `sys.path` shim exists precisely so that command works without
  `-m deploy._lib.…` from the repo root. Working as intended. **wontfix.**
- **`SkillManifest::claims_via_regex` — right observation, wrong issue.**
  Confirmed no production code branches on it; the only reads are two test
  assertions (`radiobox-voice/src/skill.rs:533`,
  `skills/reclaim_speaker.rs:243`). But it is *written* at ~25 sites across ~20
  files, so removing it is a 20-file mechanical edit, not a free deletion — and
  it self-documents each skill's router phase. This belongs to **issue 04**
  (parallel enums / "adding a skill = ~8 edits in 3 crates"), which is already
  about the cost of the registration surface. Moved there; not actioned here.

## Comments

**2026-08-31 — Unit A implemented and landed (Claude, opus-implementer).**
One commit. Deleted: `voice_bridge.rs` (205 lines) + its `pub mod` line;
`spike/router_race/` (4 files, 1126 lines) + its workspace member;
`legacy::resolve` with the file renamed `legacy.rs` → `play.rs` (the live
`play` kept); `currentOrigin`; `liveShimUrl`; the `index.ts:299` canary comment;
`tests/unit/tier2MediaSelector.test.ts` (merged into `tests/tiers/`). Fixed the
duplicated `console.error` in `markBrowserCrashed`. Kept as decided:
`clearVpnCache`, `prompt_growth_smoke.rs` + its three dev-deps,
`sounds/manifest-utility.toml`. Also removed a 3-line `Containerfile` comment
that existed only to explain the deleted spike's omission.

Evidence: `make test-local` GREEN at baseline before any edit (so no
pre-existing failure could be misattributed) and GREEN after, re-run
independently. The one new test (`logs exactly one console.error per browser
crash`) was mutation-tested by me directly — restoring the duplicate line fails
it with "expected error to be called 1 times, but got 2 times" and **no other
test in that file fails**, so it is specific, not inert. A7 lost no coverage:
all three cases unique to `tests/unit/` were carried over, and the two files
turned out to exercise *different* upstream shapes for `selectionunavailable`
(404 + `{result:…}` vs 200 + `{errors:[…]}`), both of which survive.

Critic verdict: **ship**, no blocking findings. Its two non-blocking items are
handled: the missing trailing newline in `browser.test.ts` is fixed, and the
spec-drift finding is recorded as issue 12 rather than fixed here (it needs a
spec delta).

Triage's re-scoping was vindicated on the one that mattered: `cargo check`
confirms `resolve::play` is NOT reported unused after the deletion, because the
three remaining call sites keep it live — exactly as predicted, and exactly
what the survey's original "delete `legacy.rs`" instruction would have broken.

**Chasing the critic's spec-drift finding turned up a live bug** unrelated to
this change: `resolve::search` calls `GET /resolve?q=`, which the resolver never
registers, and it never checks the response status — so a 404 body is returned
to the user as search results, with the orchestrator's contract test passing
only because its mock serves an endpoint the real resolver doesn't. Filed as
`.scratch/bbc-search-endpoint-missing/01-get-resolve-404-returned-as-results.md`.

**2026-08-31 — triage (Claude).** Verified every claim against the tree rather
than trusting the survey. Score: 9 of 12 held, 2 falsified outright
(`migrate_legacy_env.py`, `claims_via_regex`-as-free-deletion), 1 materially
mis-scoped (`legacy.rs` — would have deleted a live playback path had an agent
taken "run the deletion test" as approval). Two line references had drifted
(`index.ts` 311→299) and one file path was wrong (`skills/spotify/search.rs`).
Recommend Unit A goes to the scratch-loop as a single commit; Unit B needs
`/opsx:new` because of the `SHALL` in `resolver-packaging`.
