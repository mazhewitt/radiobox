---
name: scratch-loop
description: One iteration of the unattended agentic loop over ready-for-agent .scratch issues - pick the next loop-able issue, dispatch it to the cheapest capable model, verify with tests and a critic review, land the commit, update the issue. Takes an optional .scratch subdirectory to scope the queue to one programme (e.g. "search-improvements"). Run via /loop for continuous operation. Use when the user says "run the scratch loop", "work the agent queue", or "start the scratch-loop".
---

# Scratch loop — one iteration

> **Ultracode variant:** `.claude/workflows/scratch-loop.js` is a saved Workflow that runs
> the whole queue in one go with the same steps below. It refuses to start on a dirty tree.
> Verify is: the gate and two `adversarial-critic` lenses (spec-and-tests, couplings-and-deploy)
> in parallel, all read-only; findings de-duplicated; each blocker/major gets one refuter (a
> second only when the first is not confident); then the mutation test runs alone on the tree.
> An environment-caused red gate is re-run once and otherwise stops the loop instead of spending
> the item's retry. The retry re-verifies with the gate, a check that each round-1 finding was
> fixed or rebutted, and the mutation test — not a fresh panel. Report-only items get one
> measurer; a second plus a reconciler only when the first produced numbers.
> Invoke with `Workflow({name: "scratch-loop", args: {today: "YYYY-MM-DD", scope?: "<subdir>", only?: ["<issue file>", ...], onlyNote?: "<unit-order notes>", max?: N, finalGate?: false, coAuthor?: "Claude <model> <noreply@anthropic.com>"}})`.
> `only` is a selected grouping: an ordered list of issue files across any directories. Only
> those are worked, in that order, and a multi-unit issue becomes one item per unit (the issue
> stays `ready-for-agent` until its last unit lands). `onlyNote` carries unit-order notes.
> Every stage pins its own model and effort (Opus for the queue scan, implementer, critics,
> refuters and reconciler; Sonnet for package, gate, mutation, land and the final gate; Haiku
> for the dedupe), so a run does not depend on the session model.
> Iterations are serial (each lands a commit on main); this skill remains the manual /loop path.

Each invocation performs ONE iteration: pick one issue, implement it, verify it, land it. The `/loop` harness (dynamic pacing) re-invokes this skill until the queue is empty.

## 0. Scope

If the skill was invoked with an argument naming a `.scratch/` subdirectory (e.g. `/scratch-loop search-improvements`), the queue is **that directory only** — never widen to the rest of `.scratch`, and treat "queue empty" in step 6 as "no qualifying items left in scope". With no argument the queue is all of `.scratch`.

A scoped directory is usually a **programme** with a `README.md` that stages its issues in dependency order. When one exists, **the README's staging order wins over smallest-first** — it encodes couplings (shared test surfaces, "ship these two as one change", "fix this first") that the individual issue files don't. Read it before picking, and re-read it each iteration: landing an issue can unblock one the README had gated.

## 1. Pick

Scan for candidates:

```
grep -rl "Status: ready-for-agent" .scratch --include="*.md"     # or the scoped dir from step 0
```

Read each candidate and re-verify the four loop-ability criteria — the label is a hint, not a guarantee:

1. **Offline-verifiable**: `make test-local` can prove it done. No physical Pi, phone, prod Loki observation, or accumulated real-usage data required for the *code* to be accepted (a noted "validate on Pi before close" human step is fine — the loop ships the code and leaves the issue open with that note).
2. **No open design decisions**: the issue (or its Comments) records *what* to do. If a decision is missing, skip and note it in the file.
3. **Clear test surface**: an existing test to extend or an obvious home for a failing test (project rule: TDD).
4. **No cross-service HTTP contract changes** between satellite/orchestrator/resolver.

Also skip anything whose stated dependency is unshipped (e.g. "depends on slice 1") or whose input data doesn't exist yet.

Pick the **smallest qualifying item**. A grab-bag issue (e.g. timer-improvements/06) counts as multiple items — do ONE sub-item per iteration, and skip sub-items the issue says to fold into sibling issues.

**Assemble the dispatch package before dispatching** (learned 2026-07-21: the most repeated critic blocker was spec drift discovered post-implementation):

- Grep `openspec/specs/` for the capability the change touches; paste the relevant requirement text (or its absence) into the implementer's prompt. If the change will alter spec'd behaviour, say so up front and plan the delta as part of the iteration.
- Read the SIBLING issues in the same `.scratch/` directory and quote any recorded decisions or couplings that constrain this change (e.g. a decided mechanism in issue 01 that issue 02's fix must stay compatible with).

If an issue says "implement via OpenSpec promotion", the iteration's work IS the promotion: run the OpenSpec flow (`/opsx:ff` semantics — proposal + spec delta + tasks from the .scratch content and recorded decisions), then implement task group 1 only; later iterations continue the change's remaining tasks before picking new .scratch items.

## 2. Dispatch

- **opus-implementer agent** (DEFAULT — Opus 5.5 at low effort, model pinned to `claude-opus-5-5` in `~/.claude/agents/opus-implementer.md`): every implementation dispatch, unless you have a specific reason to reach for one of the others. No file-size or file-count bound; it is scoped by the task, not by the size of what it edits. Provide the full task spec (from the issue + recorded decisions) and the absolute working directory.
- **qwen-implementer agent** (BACKUP — free, local Qwen): still available and still works. Reach for it when you want zero token spend on a genuinely mechanical apply-style change, or when the Opus tier is unavailable. Its measured weakness is **test design, not edit mechanics**: it writes tests whose assertion doesn't match their name and doubles that cannot observe the defect, both of which pass green (2026-08-02, iteration 4: a mislabelled test left an entire branch deletable with the suite green; a by-reference span sink passed an attribute that never reached a real logger). If you dispatch it, own the test table yourself and mutation-test what it wrote.
- **Sonnet subagent** (`Agent` tool, `model: "sonnet"`, general-purpose): still fine for well-specified work when Opus is overkill.
- **Main loop (you)**: never implements; orchestrates, reviews, fixes up small review findings directly if faster than re-dispatch.

Every dispatch prompt must include: the issue file path, the recorded decision (quote it), the relevant spec text and sibling-issue couplings (from the dispatch package), the TDD requirement (failing test first), the test command to run, and this rule verbatim: "Finish the task within your turn — never end your turn waiting for a background task notification; poll the output file in-turn instead." (qwen-implementer, a Sonnet agent, and an Opus agent have all stalled on exactly this; one SendMessage resume per stall is the recovery.)

**Your spec can be the bug.** Twice in one session the dispatched implementer was handed an instruction that was wrong (retry the wrong error variant; set a span attribute after the span had already been emitted). Say so in the prompt — invite the pushback explicitly — and treat a flagged contradiction as a finding, not as the agent being difficult. The one time it was raised, it saved a green-but-inert fix; the one time it wasn't, the fix shipped broken past a passing test.

## 3. Verify

- `make test-local` must be green (the implementer runs it; re-run to confirm).
- **Never pipe a gate command** (`make test-local | tail` etc.) — the pipe's exit code masks the failure and a backgrounded pipeline reports success (this bit once: `make test-all | tail` notified exit 0 on a failed run). Redirect to a file, check `$?`, then read the tail.
- **Empirical verification rule**: when the change's correctness hinges on the runtime behaviour of an external dependency — a library kwarg, systemd directive semantics, podman/container invocation, an on-wire format — prove it against the real thing before landing: drive the installed library in a scratch harness, or run a throwaway experiment on the dev VM (cleanly removed after). Reading the docs or the code is not proof; the two worst near-misses (openwakeword's self-poisoning patience, podman ENTRYPOINT swallowing the command) were only caught by execution.
- **Mutation-test the new tests before you believe them.** A green suite proves nothing about a test you didn't watch fail. Delete the branch (or invert the condition) each new test claims to cover, re-run, confirm RED, then restore it byte-identically and confirm green. It takes about a minute and it is what caught a dead `parse_failed` branch on 2026-08-02 — the test's name said one thing and its assertion said another, and the whole branch was deletable with the suite green. Watch particularly for test doubles that cannot observe the defect: a span sink storing `attrs` by reference passed an attribute that a real logger would never have carried.
- Dispatch the **critic agent** over the diff (`git diff` + the issue file). Its pressure-test list must include at least: (a) does any `openspec/specs/` requirement now contradict the change; (b) are the tests exercising the real boundary or an over-mocked stand-in that would pass with the feature broken; (c) deploy/rollback/partial-run paths (does the change survive an old binary reading new state, a partial Ansible run, enable-before-image-rebuild); (d) cross-issue couplings from the sibling `.scratch` files; (e) is the default/unchanged path byte-identical. Address or explicitly dismiss each finding — fix small things directly, re-dispatch big things (counts as the retry).

## 4. Land

- Commit on main (project convention), one commit per issue/sub-item, message referencing the `.scratch/` path. Do NOT push, do NOT deploy — the user reviews and deploys.
- Update the issue file: `Status:` → `done (implemented <date>)` — or keep it open with a note when a human validation step remains (e.g. "code landed <date>, Pi audibility check outstanding") — plus a `## Comments` entry: what was done, test evidence, anything deferred.

## 5. Failure and escalation

- An implementation attempt that fails tests or critic review gets ONE retry. The retry is a **sharper spec, not a bigger model** — opus-implementer is already the top tier, so re-dispatch it with the failure diagnosis and the missing constraint written in, or take the remaining edits inline yourself if they're small. Do NOT keep re-dispatching; a second failure is a signal that the issue is underspecified, not a budget problem.
- Two failures → revert any half-done changes (`git checkout -- <files>`, remove new files), set `Status: ready-for-human` with a Comments entry explaining exactly what failed and why, and move on to the next item this same iteration.

## 6. Loop control

- After landing, report the iteration in one short paragraph: issue, model used, tests, commit hash, what's left in the queue. Then schedule the next iteration (per /loop) with a short delay.
- When NO qualifying items remain: run `make test-all` once as the final gate. PREFLIGHT first — the VM e2e needs the whole dev stack: the Fusion VM reachable (`ssh radiobox-vm`), the laptop dev ASR server listening (`lsof -i :8645`; start with `make asr-server-dev` if not), and laptop Ollama up (`curl -s :11434/api/version`). If any leg is down, fix or report it rather than burning a failed run. Then summarize the whole run (issues landed, escalated, skipped and why) and STOP the loop.
- Safety rails: never touch `deploy/` targets that execute against the Pi or NAS (`make deploy-*`, `make pair-*`, ansible playbooks); never edit files under `openspec/specs/` directly (spec deltas go through a change dir); never force-push or rewrite history.
