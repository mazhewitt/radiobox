# Graphify effectiveness evaluation — "where to change" + blast radius

Status: ready-for-human
Date: 2026-06-18
Graph: graphify 0.8.38, built_at_commit `7f6e75c` (== HEAD, fresh). 9,753 nodes / 17,170 edges / 722 communities.

## Question

Is graphify actually helping work out **where to change** code and the **blast radius** of a
change on this codebase — or is it noise? Evaluated against **ground truth from real merged
diffs** (the diff *is* the true answer), with a `grep`/Explore baseline.

## TL;DR verdict — **Keep, but with fixes and a demotion**

Graphify is **genuinely good at localization** ("where do I start?") for uniquely-named
free functions and for "what's in this subsystem" orientation. It is **unreliable-to-misleading
for blast radius** — exactly the half of the goal that matters most for a refactor — on the
three commonest cases here: types/structs, methods, and anything crossing a service boundary.

Net: **keep it as an orientation aid, stop treating it as the blast-radius authority, and
relax the two mandatory hooks** that currently force it ahead of every grep and every file
read. Do **not** build Phase B's blast-radius/coverage feature on `graphify affected` as-is —
see "Impact on Phase B".

## Scorecard

| Scenario (ground truth) | Localization (`explain`/`query`) | Blast radius (`affected`) | vs grep baseline |
|---|---|---|---|
| **Intra-Python free fn** — `decide_after_first_window`, `run_loop` (b418c09) | **Excellent** — `explain run_loop` accurately listed its 35 real callees (FirstWindowFacts, decide_after_first_window, _run_second_window, dispatch…) | **Good** — `affected decide_after_first_window` found caller `run_loop` **+ all 9 exercising tests** + `main`. High recall of true dependents. | **Comparable/better** — and it *grouped the tests* with the code, which grep doesn't |
| **Intra-Rust type** — `SkillOutcome`, touched in **27 files** (cfc4e59) | **Poor** — `explain SkillOutcome` arbitrarily picked the `bbc.rs` mention (degree 6, all local); hid the other 26 sites | **Broken** — bare label → "No unique node match"; canonical def → **2 affected, both in `skill.rs`. Recall ≈ 2/27 ≈ 7%** | **grep wins decisively** — 27 files in one command |
| **Intra-Rust methods** — `route_picker_only`, `dispatch_to_skill` (cfc4e59) | n/a | **Broken** — both return "**No affected nodes found**" though both have real callers. Method calls are modeled as disconnected `.foo()` nodes | grep wins |
| **Cross-service** — satellite → orchestrator `/listen` HTTP (continued-conversation) | **Blind** — `query "satellite sends audio to orchestrator listen endpoint"` returned **only markdown/doc nodes** (README, TEST_STRATEGY.md, CLAUDE.md); never surfaced `listen.rs` or the satellite HTTP client | **Blind** | grep/Explore wins — can read the client + route |
| **Spec → code** — `rationale_for` edges (356) | **Weak** — sampled edges are **intra-file docstring→function** associations (e.g. airplay_sidecar.py → its own fns), *not* `openspec/specs → implementation` links | n/a | openspec specs + grep win |
| **Headline intra-service query** — `"no-wake follow-up window dispatch"` | **Moderate** — 87 nodes; correct core (run_loop, FollowUpSignal, FirstWindowFacts, decide_after_first_window, the scripted-capture tests) mixed with cross-community noise (restart.rs) | n/a | Better than raw grep for *orientation*; noisier than `explain` |

## Why blast radius breaks (root cause)

Graphify builds **per-file symbol nodes** and links them by AST call/reference edges, but it
**does not resolve a symbol to one canonical definition across files**:

- A type used in N files becomes **N disconnected island nodes** (SkillOutcome → 27 islands).
  `affected` on any one island sees only that file; the bare label is ambiguous so it refuses.
- **Methods** (`self.foo()`) are modeled as `.foo()` call nodes **disconnected from the
  definition**, so `affected <method>` finds nothing.
- **Cross-service contracts are HTTP**, which an AST graph cannot see at all. For a 3-tier
  system (Rust orchestrator ↔ Node resolver ↔ Python satellite) this is the structural blind
  spot, and it coincides with the highest-stakes blast-radius questions.

It works precisely when the symbol is a **uniquely-named, module-level free function** called
by name (Python free fns, Rust free fns) — then call edges line up and `affected` is accurate
and even surfaces the tests.

**Critical usability trap:** an empty `affected` result is indistinguishable from "no blast
radius." Three of our scenarios returned empty/2-node answers for symbols with large *real*
blast radius. Trusting that output is worse than no tool.

## The mandatory hooks are over-scoped

`.claude/settings.json` has **two** PreToolUse hooks that inject "MANDATORY: run graphify
first":
1. before any `grep`/`rg`/`find`/`fd`/`ack`/`ag`, and
2. before **every `Read`/`Glob`** of any source/markdown file — and it instructs propagating
   the rule into every subagent prompt.

Given the accuracy profile above, forcing graphify ahead of *every* file read and grep taxes
the workflow to get an answer that is frequently narrow (types/methods) or wrong (empty =
"nothing affected"). The tool earns "try me first" for **localization**; it has not earned
"mandatory before everything."

## Recommendation (keep-with-fixes)

1. **CLAUDE.md graphify rules** — add `graphify affected "<unique-symbol>"` as the blast-radius
   command, but with an explicit caveat: *reliable only for uniquely-named free functions;
   treat empty/narrow results as "unknown, fall back to grep/rust-analyzer," never as "no
   blast radius"; it is blind across the satellite↔orchestrator↔resolver HTTP boundaries.*
2. **Demote the hooks** from MANDATORY to advisory, and **scope the Read/Glob hook down**
   (it currently fires on every source/markdown read). Keep graphify as "first-try for
   orientation," not a precondition for reading a file you already know.
3. **Prefer exact node ids/unique labels** over NLP `query` when you know the symbol — NLP
   queries drift to docs (the cross-service query returned only markdown).
4. Keep using graphify for what it's good at: `explain <free-fn>` and subsystem `query`
   orientation, and the community map for "where does this concept live."

### If you'd rather remove it
The localization win is real, so removal loses something. If you remove it, the honest
replacements are **language-native**: `rust-analyzer`/`cargo-modules` for the Rust call graph
(resolves symbols across crates — fixes the SkillOutcome/method failures), `ts-morph`/`madge`
for the resolver, plus an **explicit hand-maintained cross-service contract doc** (the one
thing no AST tool can derive). That's more moving parts than keeping graphify for orientation
and using grep/rust-analyzer for blast radius — hence the keep-with-fixes lean.

## Impact on Phase B (must read before building it)

Phase B planned to compute blast radius via `graphify affected` and read "is it tested?" from
graphify's test→code edges. This evaluation shows **both inherit the same weakness**:

- The test-edge signal worked for the **free-function** case (decide_after_first_window's
  tests showed up) but would silently report "untested" for the **type/method** cases whose
  edges are fragmented/disconnected — a false "untested," or worse a false "no blast radius."
- Therefore: if Phase B proceeds, **compute the blast radius from grep/rust-analyzer (or the
  change diff itself), not `graphify affected`**, and use graphify edges only as a
  supplementary hint. For a trustworthy "is it tested" signal, real coverage tooling
  (the deferred cargo-llvm-cov / pytest-cov / vitest option) is more reliable than graph
  edges — worth reconsidering the "graph-edge proxy" decision in light of this.

## Reproduction (commands run)

```
graphify explain "run_loop"                         # excellent localization
graphify affected "decide_after_first_window"       # good: caller + 9 tests + main
graphify explain "SkillOutcome"                      # poor: 1 file, degree 6
graphify affected "SkillOutcome"                      # "No unique node match"
graphify affected "src_skill_skilloutcome"           # 2 nodes (true blast radius = 27 files)
graphify affected "route_picker_only"                # "No affected nodes found" (has callers)
graphify query "satellite sends ... orchestrator listen endpoint"  # docs only, no code
git show --stat cfc4e59 b418c09                       # ground truth diffs
grep -rl SkillOutcome crates/.../skills/              # baseline: 27 files in one shot
```
