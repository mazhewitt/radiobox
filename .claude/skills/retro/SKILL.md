---
name: retro
description: "Conduct a retrospective on a Radiobox coding session or scratch-loop workflow run and propose changes to the agent environment (checks, standards, pointers, workflow prompts)."
disable-model-invocation: true
---

The user has asked for a **retrospective**. You suggest improvements to the coding agent's **environment** so future runs go better. You change the environment, not the code: the bug that shipped, the file that took twenty calls to find and the finding the critic missed are evidence, not the work.

Adapted from [mattpocock/skills `engineering/retro`](https://github.com/mattpocock/skills/tree/main/skills/engineering/retro). It is maintained here and deliberately not tracked in `skills-lock.json`.

## Steps

### 1. Load the writing style

Call the Skill tool with `writing-for-agents`. Every steering file, skill or prompt you propose follows it.

### 2. Find the primary sources

Ask which session if the user didn't say. The default is the current one, but in this repo the work usually happened somewhere else:

- **A scratch-loop workflow run** (most common). Records live under `~/.claude/projects/-Users-mazhewitt-radiobox/<session-id>/subagents/workflows/<run-id>/`. Read `journal.jsonl` first for the stage-by-stage outcome. Each `agent-*.meta.json` names its stage label (`impl:`, `critic:`, `refute1:`, `gate-rerun:`, `mutation`, …) next to its `agent-*.jsonl` transcript. Open transcripts only for stages that went wrong: fix rounds, gate reruns, inert mutations, implementer `pushback`/`blocked`, critic findings that were refuted.
- **An interactive session:** `~/.claude/projects/-Users-mazhewitt-radiobox/<session-id>.jsonl`. The current session is in your context.
- **What landed:** `jj log -r 'main' --limit 20`, and the `## Comments` entries the landing stage wrote into each `.scratch/` issue.

Transcripts are large. Sweep them with an `Explore` subagent and ask for moments with transcript file + line evidence, not summaries.

### 3. Look for candidates

Every candidate must trace to a specific moment in the sources. Discard any you can't point to.

- **Workflow economy.** Wall time in scratch-loop runs is the review/fix loop, not tests. For each fix round, ask whether it could have been avoided:
  - The critic was right, and the implementer could have known → a `CODING_STANDARDS.md` rule, or better context in the Package stage.
  - The critic was wrong (refuted) → a sharper lens in `.claude/workflows/scratch-loop.js` (`LENSES`, `STAGING`).
  - The issue's decision was vague → the `ready-for-agent` bar in `docs/agents/triage-labels.md`.
  - A gate rerun came from environment trouble → the gate prompt or the gate itself.
  - _Use when_ an item took more than one round, or a stage failed or retried.
- **Automated checks.** First read what exists: `run_local` in `deploy/test-all.sh`, `.github/workflows/ci.yml`, `.claude/hooks/` and `scripts/check_*.sh`. A check that exists but is unwired or silently broken is the finding, not a reinvention. Destinations, cheapest first:
  - a `scripts/check_*.sh` tripwire with a self-test under `scripts/tests/`, wired into `run_local`, following `check-source-file-size.sh`;
  - a guard test beside the code (like `satellite/tests/test_packaging_manifest.py`);
  - a `.claude/hooks/` PreToolUse guard (like `contract-fixtures-guard.sh`) for agent-only mistakes;
  - a CI job.
  - Known standing gap: no clippy, rustfmt, ESLint, Ruff, ShellCheck or ansible-lint in the gate, and CI runs only level-4 e2e. Raise it only when this session hit a mistake one of them would have caught, and name the lint.
  - _Use when_ the agent made a mistake a machine could have caught.
- **Coding standards.** The reviewers are the `adversarial-critic` agent, the scratch-loop critic lenses and the `code-review` skill. All of them read `CODING_STANDARDS.md`. Classify the miss first:
  - **Mechanical** (a banned API, an import shape, a file-location rule) → a check from the list above. Default to building the check over writing the rule.
  - **Judgement call** → a rule in `CODING_STANDARDS.md`, marked **Hard** (major finding) or **Judgement** (minor). Remove or clarify rules that produced refuted findings.
  - _Use when_ a reviewer missed a mistake, or flagged a non-mistake.
- **Memory that should be environment.** `MEMORY.md` entries named "landmine", "gotcha" or "not a regression" mean the environment let the mistake happen again. Propose the check or pointer that retires the memory. Also flag memories this session contradicted. Retro does not write memories.
- **Steering files.** `CLAUDE.md`, `AGENTS.md` and `GEMINI.md` load into every session, so they hold navigation pointers only. Look for steering that belongs in `CODING_STANDARDS.md` or a check, and for instructions that changed nothing in this session (no-ops). The same applies to agent definitions (`.claude/agents/`, `~/.claude/agents/`) and the `RAILS`/`STAGING` prompt blocks in `scratch-loop.js`. _Use when_ the session ignored or tripped over one of them.
- **Navigation.** Did the agent take a long time to find a file or fact? Add a pointer from somewhere it already reads: the `.scratch/` issue, `CONTEXT-MAP.md`, `docs/agents/`, the relevant skill. _Use when_ finding something took many calls.
- **Tool economy.** Expensive or repeated calls: unfiltered log dumps, rebuilding to re-run one test, polling. _Use when_ a call returned far more than it needed.
- **Information access.** Information the agent could not reach: Pi logs via Loki (query through `ssh radiobox-pi`), the VM journal, NAS clips, Mac Studio. _Use when_ the agent guessed because it couldn't look.

### 4. Present

List candidates in severity order. For each, give:

- the category;
- the evidence (transcript or journal path + line, or commit);
- the proposed change and its destination file;
- the rough cost.

Treat the order as a first draft: a quiet, expensive mistake can outrank a loud, cheap one. Then ask which to apply. Nothing changes until the user picks.

### 5. Apply the picked ones

- If a workflow is running in the default workspace, make the edits in a jj workspace (`jj-workspaces` skill), because jj sweeps stray edits into the workflow's next commit.
- A new check gets a self-test that proves it fails on the bad case.
- Land it like any change: `make test-local`, commit on `main`.

## Reference

### Implementation vs review

Every change passes through implementation and review. The implementer (`opus-implementer`, or the Implement stage) carries the most context pressure: it explores, writes and debugs. The reviewer (`adversarial-critic`, `code-review`) receives a diff. Standards therefore belong to the reviewer: they go in `CODING_STANDARDS.md` and the critic lenses, never in `CLAUDE.md`.

### Where things go

| File | Loaded | Holds |
| --- | --- | --- |
| `CLAUDE.md` / `AGENTS.md` / `GEMINI.md` | every session | navigation pointers, safety rails |
| `CODING_STANDARDS.md` | review only | Hard and Judgement rules, mechanical-enforcement table |
| `.claude/workflows/scratch-loop.js` | scratch-loop runs | stage prompts, lenses, rails |
| `docs/agents/*.md` | on pointer | tracker, triage and domain conventions |
| `TEST_STRATEGY.md` | on pointer | which test surface to use |
| `.claude/skills/`, `~/.claude/skills/` | description always, body on use | procedures |
| `MEMORY.md` + memory files | every session (index) | facts not derivable from the repo; shrinks as checks replace landmines |
