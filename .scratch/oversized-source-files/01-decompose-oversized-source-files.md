# Keep source files from outgrowing the people and agents that read them

Status: done (2026-08-02) — the crossing tripwire shipped, and the two
decompositions **dropped out on a null result** from this issue's own
"Do this first" gate (median 4.2% of implementer context, max 7.9% — see the
Progress log). What remains of the issue is the shipped gate plus the
shrink-on-touch rule, both of which are now standing behaviour rather than
work. Re-scoped 2026-08-02 (see "Decision 2"), amended by "Decision 3".
`make test-all` outstanding as the scratch-loop's final gate.
Reported: 2026-07-25
Reporter: mazda (from a source-file line-count audit)
Triaged: 2026-07-25 (decisions recorded at the bottom)
Re-scoped: 2026-08-02 — directory renamed from
`oversized-source-files-qwen-eligibility`, which named a rationale that no
longer exists.

## Decision 2 (mazda, 2026-08-02) — re-scope

**The original premise is void, twice over.** Everything below this section was
justified by "Why this exists": shrink files under ~400 lines so the free
qwen-implementer can service them. Neither half of that survives.

1. **The bound it quotes no longer exists.** This issue cites
   `.claude/skills/scratch-loop/SKILL.md:38` — *"no surgical edits inside files
   over ~400 lines"*. That line is gone. SKILL.md:44 now makes
   **opus-implementer** the default dispatch tier, explicitly with "no
   file-size or file-count bound; it is scoped by the task, not by the size of
   what it edits."
2. **The bound was never real.** Per `docs/agents/qwen-implementer.md`, the
   file-size theory was retracted **twice** against actual round transcripts.
   Qwen's real failure modes are test design, caller Bash timeouts, denied
   edit-recovery commands and thinking runaways — surgical edits work. So P1
   was partly chasing a phantom.

The issue had already half-noticed this: its own "Agent-routing caveat" admits
the decomposition diffs are *not* qwen-eligible. The work was always
paid-model work buying a free-model capability, and that trade is now strictly
negative.

### What the re-audit showed (2026-08-02)

| | 2026-07-25 (P1 landed) | 2026-08-02 |
|---|---|---|
| prod source files >400 | 58 | **66** |
| >700 | — | 31 |
| >1000 | — | 12 |
| >1500 | — | 1 |

P1 spent ~60 commits to move ~60 → 58. **Eight days of ordinary feature work
put it at 66.** Two files did most of it:

- `crates/radiobox-orchestrator/src/skills/bbc.rs` — 883 → **1699**
- `crates/radiobox-orchestrator/src/on_demand.rs` — 274 → **991** (crossed from
  comfortably compliant to near-P1 scale in a week, unnoticed)

The countervailing fact, and the reason this issue is re-scoped rather than
closed: **decomposition holds where it happened.** `wakeword.py` is still 95,
`playback.ts` 260, `playRoute.ts` 270, `control_lights/mod.rs` 250 — not one
P1 file regressed. The technique works. It is the *campaign framing* that
loses: a one-shot sweep races feature velocity, and feature velocity is
currently winning about 4:1.

### Options considered, and why they were rejected

- **Close it outright.** Honest about the dead premise, but throws away the one
  thing P1 proved, and leaves a 1699-line file that is also the repo's
  second-most-edited — every future dispatch into it pays the read cost.
- **Run P2/P3 as written on a navigability justification.** Rejected. ~31 files
  over 700; at P1's ratio that is 100–200 pure-refactor commits. Worse, the
  safety net is thinner than guardrail 4 assumes: behaviour-preservation is
  asserted by `make test-local`, and `.scratch/`'s own bug-storm assessment
  concluded the recent production failures were health-probe and LLM-drift gaps
  **that suite does not catch**. Large refactors verified by a suite with known
  blind spots, across the exact files in-flight search/voice work is editing.
- **Churn × size sweep, then close.** Right instinct, wrong size — see below;
  its top two are adopted, its tail is not.

### Decided

**A standing rule instead of a campaign, plus exactly two retroactive files.**

1. **Shrink-on-touch.** If you are already editing a file over the tripwire,
   extract the seam you are working in as part of that diff. The cost lands
   where the context is already loaded. This is guidance for dispatch prompts
   and for `apply.md`-style work, not a gate.
2. **A crossing tripwire at 800 lines.** Not the standing set — a check that
   fires when a diff pushes a production source file *from under 800 to over
   800*. Rationale for the number: it has no agent-capability basis any more,
   so it is picked, not derived. 400 would fire on 66 files immediately and be
   ignored within a week; 800 is where a file is plausibly more than one
   concern, and a crossing-only check fires rarely enough to still mean
   something. Preferred mechanism: a script plus a checked-in baseline, wired
   into the existing `make test-local` gate, failing **only** on a new
   crossing. Pre-existing over-bound files are grandfathered by the baseline.
3. **Two retroactive decompositions, ranked by churn × size** — commits since
   2026-06-01:

   ```
   16 commits    952  server.rs
   14 commits   1699  skills/bbc.rs
   10 commits    991  on_demand.rs
    9 commits    788  airplay_sidecar.py
    8 commits    917  skills/timer.rs
   ```

   Take **`skills/bbc.rs` and `on_demand.rs`** only. They are the two that
   produced the regression, and they are hot. `server.rs` churns more but is
   mostly wiring; it is not adopted. Refactoring a 1152-line maths parser
   nobody has touched since June buys nothing — that is the whole argument
   against the tail.
4. **P3 is closed.** 400 was never a real threshold; re-running a sweep against
   a number with no remaining basis is churn.
5. **P2 is closed except the two files named in (3).**

### Decision 3 (mazda, 2026-08-02) — grandfathered files get a growth band

Decision 2 item 2 said the tripwire fires **only** on a new crossing. That is
amended: a file already over the bound also fails once it grows more than
**+100 lines** above its recorded baseline anchor.

**Why the amendment.** The "Do this first" gate below returned a null result on
2026-08-02, so `bbc.rs` and `on_demand.rs` are *not* being decomposed and stay
at 1830 / 991 permanently. Under a literal crossing-only rule they are then
never checked again, and `bbc.rs` could go 1830 → 3000 exactly as it went 883 →
1699 — the precise failure this issue was opened for. Crossing-only was safe
while the two files were going to be split; with the split dropped it is not.

**Why +100 rather than a strict ratchet.** A no-growth ratchet fires on ordinary
feature work in the repo's two hottest files, and a gate that fires on ordinary
work gets disabled. +100 absorbs normal feature commits and catches sustained
drift.

**Binding constraint on the accept path** (from the design critique — this is
what makes the band safe rather than decorative): `--update-baseline` may only
ADD new entries and RAISE entries that are **currently failing**. An entry that
passes keeps its recorded anchor byte-for-byte. Without this, accepting an
unrelated new file silently re-anchors every over-bound file to its current
size, granting each a fresh +100 — an unbounded staircase, each step landing in
a diff nominally about something else. It may additionally LOWER or DROP entries
whose file has shrunk or gone, which is always a tightening.

### Do this first, and be willing to stop

Before either decomposition, **measure the thing the remaining justification
rests on**: take one recent dispatch that read `bbc.rs` and work out what
fraction of the implementer's context went to reading it (round logs live under
`~/.claude/projects/<dispatch-workdir-slug>/`).

- If the fraction is **large**, proceed with (3) — the context argument holds.
- If it is **small**, **stop and report**. The rule in (1)+(2) is then the whole
  of this issue, and the two decompositions drop out. Do not refactor anyway
  because the issue says to; recording a null result here is a valid and
  preferred outcome.

This is a decided procedure, not an open design question — the loop may run it.

### Ordering constraint

`bbc.rs` and `on_demand.rs` are actively edited by the search/voice work — see
[[../search-improvements/11-bbc-intent-live-radio-misfire]], which names
`bbc.rs` in its own "Where it lives". Sequence around in-flight work rather
than loop-scheduling these two blind; land the tripwire (2) first, since it is
independent and cannot collide.

## Progress log

### 2026-08-02 — Tripwire shipped (item 2 of Decision 2, as amended by Decision 3)

`scripts/check-source-file-size.sh` + `scripts/source-file-size-baseline.txt`
(25 grandfathered entries, all anchored to today's real sizes — every entry is a
first-time add, none inherited from stale data), proven by
`scripts/tests/test_check_source_file_size.sh` (26 assertions against throwaway
git fixture repos, plus one real-repo self-check). Wired as the **last** stage of
`run_local()` in `deploy/test-all.sh`, so it runs on both `make test-local` and
`make test-all` with no Makefile change. Gate cost ~2.2 s.

Placed last on UX grounds, not spec grounds: a developer mid-TDD on a crossed
file still gets their functional test results before the size complaint. (An
earlier draft of this note claimed the placement avoided a `test-harness` spec
conflict — the review refuted that. `openspec/specs/test-harness/spec.md`
constrains only local-stage-before-VM-stage ordering, nothing *within*
`run_local()`, so any placement would have been spec-legal. No spec delta
needed, consistent with the issue's "standalone cleanup diff, not an OpenSpec
change" decision.)

Verification beyond a green suite: every behaviour was mutation-tested — the
implementation was broken, the specific test watched go RED, then restored
byte-identically. Kills confirmed for re-anchoring a passing entry, disabling
the +100 band, dropping `core.quotePath=false`, reverting the line count to
`wc -l`, and breaking baseline header generation.

Two holes found by the adversarial review and fixed before landing:

1. **`wc -l` undercounts by one when the last line has no trailing newline.**
   Demonstrated with a real 801-line file that passed the 800 bound. Since
   `wc -l` counts newline *characters*, this silently exempted exactly the class
   of file the gate exists to catch — and Python sources and hand-edited files
   routinely lack the trailing newline rustfmt/prettier enforce. Now counts via
   `awk 'END { print NR }'`, with a ragged-file fixture.
2. **`git ls-files` C-quotes non-ASCII paths** under the default
   `core.quotePath=true`, so they failed the existence filter and became
   permanently invisible. Now `git -c core.quotePath=false`, with a fixture.

Deliberately not fixed, recorded instead:

- **`cargo fmt --all -- --check` is red on an unmodified tree** (76 hunks / 24
  files) and **`cargo clippy --all-targets -- -D warnings` exits 101**
  (`radiobox-common/src/skill_prompts.rs:1021`, `radiobox-asr-client/build.rs:13`
  fail before the orchestrator crate is reached, so that crate is effectively
  never linted). Both pre-existing, both deserve their own issue.
- The real-repo self-check's "independent reference pipeline" is a copy of the
  production pipeline. It catches an edit to one copy but not a first-party tree
  missing from both. No such tree exists today (`crates`, `resolver`,
  `satellite`, `airplay`, `tts`, `tools/*` are the only `*/src` roots).
- Scope is `src/`-rooted by construction: crate-root `build.rs` and any future
  `bin/` dir are invisible to the gate. Nothing outside `src/` exceeds 800 lines
  today.

**Coupling worth knowing before dispatching queued work:** `spotify/search.rs`
is anchored at 1082 and `timer/service.rs` at 1343, each with +100 headroom.
`.scratch/search-improvements/13-spotify-response-model.md` fits comfortably.
`.scratch/timer-improvements/03-multi-timer-core-service.md` plausibly will not
— that feature diff will need its own `--update-baseline` raise, landing as a
reviewable line in the same diff. That is the designed consequence, not an
obstruction.

### 2026-08-02 — "Do this first" gate run: NULL RESULT, the two decompositions drop out

Ran the mandatory measurement at lines 111–124 before touching either file.
Per that section's own instruction, the result is small, so this is a **stop and
report**: `bbc.rs` and `on_demand.rs` are **not** being decomposed, and the
standing rule (1) + the crossing tripwire (2) are now the whole of this issue.

**Method.** Scanned all 136 subagent dispatch transcripts under
`~/.claude/projects/-Users-mazhewitt-radiobox{,-search}/**/subagents/`. Twenty
genuine prior dispatches read `bbc.rs`. For each, measured the bytes of the
`bbc.rs` read result against that agent's peak context (input + cache-read +
cache-creation tokens at its high-water mark). The design run that produced this
entry was excluded — it reads `bbc.rs` by construction and would have flattered
the number.

**Result — fraction of implementer context spent reading `bbc.rs`:**

| | % of peak context |
|---|---|
| median | **4.2 %** |
| max (worst single dispatch, 2026-07-27) | **7.9 %** |
| min | 1.3 % |

Range across 20 dispatches: 2 462 – 13 266 tokens against contexts of 46 k – 303 k.

**Why it is even weaker than 4.2 % suggests.** The whole file is ~14 800 tokens,
but only one of the twenty dispatches read anything close to all of it. The rest
issued offset/limit slice reads and pulled 2 500–6 900 tokens — implementers
already navigate to the region they need rather than swallowing the file. The
context tax the decomposition was meant to remove is largely not being paid.

**Conclusion.** The context argument does not hold at 1830 lines. Decomposing
`bbc.rs` and `on_demand.rs` would cost a large refactor — verified only by a
suite this issue itself records as having health-probe and LLM-drift blind spots
— to reclaim a median 4 % of context, on the two files in-flight search work is
actively editing. Recorded as the preferred null result.

Two further findings from the design pass, kept because they outlive this issue:

- **The tree is not `cargo fmt`-clean.** `cargo fmt --all -- --check` reports 76
  hunks across 24 files in three crates. Any plan with a bare `cargo fmt` step
  would have dragged ~25 unrelated files into its diff.
- **`cargo clippy --all-targets -- -D warnings` does not pass anywhere.** It
  exits 101 on an unmodified tree — `radiobox-common/src/skill_prompts.rs:1021`
  and `radiobox-asr-client/build.rs:13` fail before the orchestrator crate is
  reached, so that crate is effectively never linted. Pre-existing; not fixed
  here; worth its own issue.

### 2026-07-25 — Priority 1 complete (agent run, jj workspace radiobox-refactor)

All six P1 outliers eliminated; ~60 seam-extraction commits, each landed on a
green `make test-local`, plus an adversarially-reviewed cleanup commit. Final
sizes: `wakeword.py` 3356→95 (19 new satellite modules, all ≤298),
`playback.ts` 2039→264 (12 new resolver modules), `weather` mod.rs 272,
`waste_collection`/`spotify` converted to dir pattern (<300 per file),
`control_lights/mod.rs` <300. Review blocker fixed en route: `playRoute.ts`
(touched at 515) decomposed to 264 (+4 route modules). Re-audit: production
files >400 now **53** (was ~60); `graphify update` committed.

Batched `make test-all` (VM) **passed 2026-07-25 evening**: deployed the tip
(`695feca9`) to the Fusion VM (7/7 services healthy) and ran the full
regression — local suites plus VM audio/wake-word e2e (play/stop fixtures,
follow-up clarify with real Gemma, Tier-1 RSS live integration 9/9). Live-audio
e2e skipped as usual (`RADIOBOX_E2E_LIVE_AUDIO` unset). Batch is merge-ready.

Follow-ups surfaced by review (not in this pass's scope):
- Satellite flat `py-modules` packaging now installs generically-named
  top-level modules (`config`, `capture`, `health`, `dispatch`, `windows`,
  `ack`) — consider a `radiobox_satellite/` package namespace.
- `control_lights/` siblings `hue.rs` (1097) and `colour.rs` (792) still over
  the bound — they're P2-tier work, listed below.
- Touched-but-not-shrunk call-site files: `resolver/src/index.ts` (335),
  pre-existing `zone.ts` (619), orchestrator `server.rs` (858).
- In-flight `openspec/changes/*` docs still reference pre-split
  `skills/spotify.rs` paths — left as historical record, flag if unwanted.

Next: P2 tier per the list below (timer/service.rs 1343, conversation.rs 1315,
skill_prompts.rs 1232, weather_client.rs 1182, maths/parser.rs 1152, the
spotify client trio, radiobox-voice tools/ollama), then re-audit before P3.

## Why this exists

> **Superseded 2026-08-02** — this rationale is void; see Decision 2. Kept as
> the record of what P1 was done for. The quoted SKILL.md line no longer
> exists, and the bound it describes was retracted against transcripts.

The scratch-loop routes mechanical apply-style work to the **qwen-implementer
agent** (free, local). Per `.claude/skills/scratch-loop/SKILL.md:38`, that agent
has a hard bound:

> no surgical edits inside files over ~400 lines (its one hard failure was a
> timeout mid-edit in a ~700-line file; greenfield tests/modules of any size are
> fine).

An audit found **94 files over 400 lines**, ~60 of them production source. Every
one of those is a file the scratch-loop currently **cannot** route to qwen for a
bug-fix or tweak — it must fall back to a paid model or fail mid-edit. Shrinking
the worst offenders below ~400 lines widens the set of issues the free agent can
land unattended, and improves navigability for humans and graphify alike.

Note the bound is about *surgical edits into existing files*, not total LOC, so
the goal is **seam-based extraction** (move cohesive concerns into new modules),
not line-golfing. **Target: every touched file ends under 300 lines** (~25%
headroom below the 400 bound so normal growth doesn't re-breach it). New
extracted modules are greenfield and unconstrained.

## Scope

In-scope: production source files (`crates/*/src`, `resolver/src`,
`satellite/src`, `airplay/src`, `tts/src`). Out-of-scope for now: test files,
`examples/`, `spike/`, and `scripts/spikes/` — qexempts greenfield tests, and
these are rarely qwen edit targets. Track those separately if they become a
routing problem.

## Priority 1 — extreme outliers (>1500 lines)

These are the highest-value and each has clear internal seams already visible.

### `satellite/src/wakeword.py` — 3356
Not one concern; it's the whole satellite audio stack in one module. Candidate
extractions (each is a cohesive cluster of existing free functions/classes):
- **`audio_playback.py`** — `_pwplay_command`, `_run_playback_command`,
  `_play_wav_blocking`, `stop_result_playback`, `_ResultSuperseded`.
- **`canned.py`** — `load_canned_manifest`, `_build_canned_by_id`,
  `play_canned_by_id`, `_select_ack_path`, `play_late_boop`,
  `play_didnt_catch_that`.
- **`chime.py`** — `_resolve_chime_path`, `_play_chime_via_sounddevice`,
  `_write_chime_with_lead_in`, `_play_chime_via_aplay`, `_warmup_lead_in_pcm`.
- **`warmup.py`** — `start_warmup`, `stop_warmup`, `_reap_warmup`,
  `warmup_gate_wait_ns`, epoch accessors.
- **`follow_up.py`** — `FollowUpSignal`, `parse_follow_up_signal`, `FollowUpArm`,
  `arm_follow_up`, `take_pending_follow_up`, `follow_up_arm_superseded`.
- **`config.py`** — `Config`, `load_config`, `_non_negative_int/_float`, `_bool`.
- **`capture.py`** — `alsa_frames`, `fixture_frames`, `flush_capture_queue`,
  `_AecResidualAccumulator`, `residual_rms_dbfs`, resample helpers.
Leaves `wakeword.py` as the detection loop + dispatch. Target: each new module
<400; core loop <400. Big test surface (`satellite/tests/test_wakeword_*`)
already exists — extraction should keep imports stable via re-export shims if
tests reach in by module path.

### `resolver/src/playback.ts` — 2039
Three self-contained subsystems inside one file:
- **`watchdog.ts`** — `evaluateWatchdogTick`, `WatchdogTracker/Decision/
  Observation`, respawn span emitters, timer start/stop, `readStallThresholdMs`.
- **`liveShim.ts`** — `isLiveShimUrl`, `masterUrlContentRef`,
  `maybeTriggerLiveShimReopen`, `seekLiveEdgeBody`, `shimToMasterInlineBody`,
  `swapMasterToShimAndSeekBody`, `performLiveShimReopen`, `probeMasterReachable`.
- **`mpvIpc.ts`** — `parseMpvMessages`, `handleMpvEvent`, `handlePropertyChange`,
  `handlePause/Idle/PlaybackTimeChange`, IPC settle/reject, `buildMpvArgs`,
  `build{Pause,Unpause}IpcCommands`.
Leaves `playback.ts` holding `PlaybackState` types + the public play/stop API.
Keep the `__*ForTests` hooks exported from wherever their target moves.

### orchestrator skills (`weather.rs` 1867, `waste_collection.rs` 1820,
`spotify.rs` 1701, `control_lights/mod.rs` 1503)
The codebase already uses the `skills/<name>/mod.rs + submodules` pattern
(`control_lights/`, `maths/`, `playback_control/`). Apply it to the single-file
skills: convert `skills/weather.rs` → `skills/weather/{mod,format,dispatch}.rs`
etc. Natural seams per skill: LLM-facing tool defs / scoped prompt, request
dispatch + envelope building, and response formatting. `control_lights/mod.rs`
is already a dir — split its 1503-line `mod.rs` by pushing dispatch and
formatting into sibling files (`hue.rs`/`colour.rs` already exist alongside it).

## Priority 2 — 700–1500 lines (~20 files)

> **Closed 2026-08-02 except `skills/bbc.rs` and `on_demand.rs`** (Decision 2).
> Neither was in this list — both grew into it after P1. The clusters below are
> not being decomposed; they are grandfathered by the tripwire baseline.

Same seam-extraction approach, lower urgency. Notable clusters:
- **Spotify**: `spotify/{playback,search,episodes,token}.rs`, `skills/spotify.rs`
  — a coherent group; a single decomposition pass could rework the boundary
  (search vs playback vs episode listing) rather than shrinking each in place.
- **Timer**: `timer/service.rs` (1343), `skills/timer.rs` (913) — see the
  existing `.scratch/timer-improvements/` issues; fold the split into that work
  rather than duplicating.
- **Maths**: `skills/maths/{parser,skill,units}.rs` — parser at 1152 is a
  grammar; splitting by production group is natural.
- Others: `conversation.rs` (1315), `skill_prompts.rs` (1232),
  `weather_client.rs` (1182), `playback_ops/seek_relative.rs` (951),
  `confirmation.rs` (866), `follow_up.rs` (861), `server.rs` (858),
  `radiobox-voice/src/{tools,ollama}.rs`.

## Priority 3 — 400–700 lines (~30 files)

> **Closed 2026-08-02** (Decision 2). 400 was never a real threshold.

Marginally over the bound. Many will drop under 400 for free as shared helpers
move out during P1/P2. Re-run the audit after P1/P2 before touching these
individually — don't churn files that a dependency extraction will fix anyway.

## Approach / guardrails

1. **Seam extraction, not line-golfing.** Move whole cohesive units into new
   files; don't compress logic to hit a number. Every touched file ends **<300
   lines**.
2. **One file (or one skill) per diff**, TDD per `CLAUDE.md`: the existing test
   suite is the safety net — extraction must be behaviour-preserving.
3. **Update all call sites in the same diff.** No re-export shims — when code
   moves, fix every `import` / `use` / test reference to the new path so no shim
   cruft is left behind and the original file's line count actually drops.
   Because this makes the diffs multi-file, use `grep` / `rust-analyzer` to find
   every reference — **do not trust `graphify affected`** for blast radius here
   (per `CLAUDE.md`, it's unreliable for types/methods and blind across the
   satellite↔orchestrator↔resolver boundaries).
4. **Landing gate: `make test-local` green.** The agent lands each diff on a
   green `make test-local`; `make test-all` (local + Fusion VM) runs later in a
   batched human/CI pass, not per-diff — keeps the loop autonomous without a VM
   dependency. Flag any diff that touches VM-only behaviour so the batched
   `test-all` pass knows to scrutinise it.
5. **Re-run the audit + `graphify update .`** after each priority tier; measure
   how many production files dropped below 300 (the real success metric).

### Agent-routing caveat

> **Superseded 2026-08-02** (Decision 2). This paragraph is the closest the
> original triage came to spotting the flaw: it concedes the diffs are not
> qwen-eligible, i.e. that the work spent a paid model to buy a free-model
> capability. Worth keeping visible — a stated payoff that the plan itself
> cannot collect is the tell to look for next time.

Guardrail 3 (update all call sites) makes many diffs span >2 files, and the
source files being edited are by definition >400 lines — i.e. **the edit itself
is a surgical edit inside an over-bound file, which is exactly what the
qwen-implementer cannot do.** So the *decomposition diffs themselves are NOT
qwen-eligible*; route them to a more capable model. What this issue unlocks is
**future** work: once a file is under 300, later bug-fixes inside it become
qwen-routable. Treat this issue as `ready-for-agent` for a capable agent, not
specifically the free local one.

## Success metric

> **Replaced 2026-08-02** (Decision 2). The old metric below is unreachable by
> construction — it counts a standing set that ordinary feature work refills
> faster than a sweep can drain it (58 → 66 in eight days). The new metric is a
> **rate, not a level**: after the tripwire lands, the number of *new* crossings
> of 800 lines should be ~0 per month, and each one that does happen should be a
> deliberate, visible decision at the time rather than an audit finding weeks
> later. `bbc.rs` and `on_demand.rs` end under 800 if (3) proceeds.

Production source files >400 lines: **~60 → target <20**; every touched file
ends **<300**, with all four >1500-line outliers eliminated. Each file brought
under 400 is new territory the scratch-loop's free qwen agent can service
unattended on future edits.

## Recommended execution order

1. `resolver/src/playback.ts` (2039) — cleanest seams (watchdog / liveShim /
   mpvIpc are already near-separable), self-contained TS, good first diff to
   validate the workflow and the <300 target.
2. `satellite/src/wakeword.py` (3356) — highest payoff; extract the 7 modules
   listed above one at a time (each extraction is its own diff), not in one go.
3. The single-file orchestrator skills (`weather.rs`, `waste_collection.rs`,
   `spotify.rs`) → `skills/<name>/` dirs.
4. `control_lights/mod.rs` (already a dir — push dispatch/format into siblings).
5. P2 tier, then re-audit before touching P3 (many P3 files drop <400 for free
   once shared helpers move during P1/P2).

## Decisions (triaged 2026-07-25)

> **Partly superseded 2026-08-02** by Decision 2. Still binding for any
> decomposition that does go ahead: seam extraction not line-golfing, one file
> per diff, update all call sites with no re-export shims, `make test-local`
> green per diff. No longer binding: the **<300 target** (it existed only to
> leave headroom under the dead 400 bound — the two remaining files should end
> under 800 and be coherent, which is the actual goal), and the standalone
> tracking of the timer/spotify decomposition, which is closed with P2.

- **Vehicle:** standalone cleanup diffs in `.scratch/`, **not** an OpenSpec
  change. One file (or one extraction) per diff; seam boundaries per the
  extraction lists above.
- **Timer + Spotify:** decomposition tracked **here**, in this issue — not folded
  into the existing `.scratch/timer-improvements/` or spotify threads. Watch for
  collisions with in-flight timer/spotify work and rebase around it.
- **Target:** **<300 lines** per touched file (headroom below the 400 bound).
- **Call sites:** **update all references** in the same diff; no re-export shims.
- **Landing gate:** **`make test-local` green** per diff; `make test-all` batched
  later, not per-diff.

## Audit data

Full 94-file list (production + tests) captured in the audit run on 2026-07-25;
reproduce with:

```
find . -type f \( -name '*.rs' -o -name '*.ts' -o -name '*.py' \) \
  -not -path './target/*' -not -path '*/node_modules/*' -not -path './.git/*' \
  | xargs wc -l | awk '$1 > 400 && $2 != "total"' | sort -rn
```
