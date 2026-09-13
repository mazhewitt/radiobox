---
name: "OPSX: Apply"
description: Implement tasks from an OpenSpec change (Experimental)
category: Workflow
tags: [workflow, artifacts, experimental]
---

Implement tasks from an OpenSpec change.

**Input**: Optionally specify a change name (e.g., `/opsx:apply add-auth`). If omitted, check if it can be inferred from conversation context. If vague or ambiguous you MUST prompt for available changes.

**Steps**

1. **Select the change**

   If a name is provided, use it. Otherwise:
   - Infer from conversation context if the user mentioned a change
   - Auto-select if only one active change exists
   - If ambiguous, run `openspec list --json` to get available changes and use the **AskUserQuestion tool** to let the user select

   Always announce: "Using change: <name>" and how to override (e.g., `/opsx:apply <other>`).

2. **Check status to understand the schema**
   ```bash
   openspec status --change "<name>" --json
   ```
   Parse the JSON to understand:
   - `schemaName`: The workflow being used (e.g., "spec-driven")
   - Which artifact contains the tasks (typically "tasks" for spec-driven, check status for others)

3. **Get apply instructions**

   ```bash
   openspec instructions apply --change "<name>" --json
   ```

   This returns:
   - Context file paths (varies by schema)
   - Progress (total, complete, remaining)
   - Task list with status
   - Dynamic instruction based on current state

   **Handle states:**
   - If `state: "blocked"` (missing artifacts): show message, suggest using `/opsx:continue`
   - If `state: "all_done"`: congratulate, suggest archive
   - Otherwise: proceed to implementation

4. **Read context files**

   Read the files listed in `contextFiles` from the apply instructions output.
   The files depend on the schema being used:
   - **spec-driven**: proposal, specs, design, tasks
   - Other schemas: follow the contextFiles from CLI output

5. **Show current progress**

   Display:
   - Schema being used
   - Progress: "N/M tasks complete"
   - Remaining tasks overview
   - Dynamic instruction from CLI

6. **Implement tasks (loop until done or blocked)**

   For each pending task:

   **a. Choose dispatch path**

   Read the task line and the surrounding section in `tasks.md`, then judge:

   - **Specified task** — one well-scoped behavioral change with an identifiable test surface and no design decisions left open. Dispatch the **`opus-implementer` subagent** (Agent tool, `subagent_type: opus-implementer`) — it writes the failing test, makes it pass, verifies independently, and returns a `Status: done | escalating | blocked` report. There is **no file-count or line-count bound** on what it can take: judge by whether the task is *decided*, not by how much code it touches.
     Brief it with: the change name, the verbatim task line *with its task number*, the absolute working directory, paths to the relevant `proposal.md` / delta spec / `design.md` sections, and any constraints established earlier in this conversation that the agent wouldn't otherwise see. Invite pushback explicitly — **your brief can be the bug**, and a flagged contradiction is a finding, not the agent being difficult.
     (`qwen-implementer` remains available as a zero-token-spend backup for genuinely mechanical apply-style tasks. Its weakness is test design, not edit mechanics: if you use it, own the test table yourself and mutation-test what it wrote.)
   - **Judgment-heavy or cross-cutting task** — design choices not yet settled, spans subsystems, depends on conversation context you can't hand over, or touches the architectural seams (Rust/Node split, browser-control accessibility tree, content-tier fallback). Implement inline.

   **b. Implement / supervise**

   - **Subagent path**: read the returned `Status` report. On `done`, sanity-check the diff and the test the agent claims is passing — and **check the test can actually fail**: break the behaviour it covers, confirm RED, restore it. A green suite proves nothing about a test nobody watched fail, and the two ways it goes wrong are invisible on inspection (an assertion that doesn't match the test's name; a double that can't observe the defect). Read the report's **Pushback / assumptions** section before accepting: if the agent flagged a contradiction in your brief, resolve that before moving on. On `escalating` or `blocked`, take over inline using the agent's report as a starting point — *do not redispatch the same task unchanged*; if you redispatch at all, it must be with a sharper spec that answers why it stalled.
   - **Inline path**: keep changes minimal and focused. Same TDD discipline applies (failing test first for bug fixes — project rule).

   **c. Mark complete**

   Update `tasks.md`: `- [ ]` → `- [x]`. You own task status regardless of who wrote the code.

   **Pause if:**
   - Task is unclear → ask for clarification
   - Implementation reveals a design issue → suggest updating artifacts
   - Error or blocker encountered → report and wait for guidance
   - User interrupts

7. **Critic review at boundaries**

   Dispatch the **`critic` subagent** (Agent tool, `subagent_type: critic`) at these points:

   - After completing a logical task group — typically a top-level numbered section in `tasks.md`, or several closely related tasks.
   - Before announcing "all done" and suggesting archive.
   - Any time the user explicitly asks for a review.

   Brief the critic with: the change name, what was just implemented (file list or diff range), and the spec sections the work was meant to satisfy.

   **Address or dismiss every finding — on the record.**

   The critic returns findings under Blocking / Should address / Worth considering / Out of scope. For each:

   - **Blocking** → fix it, or write in the conversation why it doesn't apply. Do *not* cross this boundary (mark group done, proceed to archive) with unresolved blocking findings. A fix may spawn new tasks — add them to `tasks.md` if substantive and dispatch the `opus-implementer` again if the fix is itself well-specified.
   - **Should address** → fix, or state the deferral reason in the conversation. Defer-with-reason is fine; silent skipping is not.
   - **Worth considering** / **Out of scope** → a one-line acknowledgement is enough ("noted, leaving as-is because X"), but never silent skipping.

   The conversation is the decision record the user reads later. A dismissed finding must be visibly dismissed.

8. **On completion or pause, show status**

   Display:
   - Tasks completed this session
   - Overall progress: "N/M tasks complete"
   - If all done: suggest archive
   - If paused: explain why and wait for guidance

**Output During Implementation**

```
## Implementing: <change-name> (schema: <schema-name>)

Working on task 3/7: <task description>
[...implementation happening...]
✓ Task complete

Working on task 4/7: <task description>
[...implementation happening...]
✓ Task complete
```

**Output On Completion**

```
## Implementation Complete

**Change:** <change-name>
**Schema:** <schema-name>
**Progress:** 7/7 tasks complete ✓

### Completed This Session
- [x] Task 1
- [x] Task 2
...

All tasks complete! You can archive this change with `/opsx:archive`.
```

**Output On Pause (Issue Encountered)**

```
## Implementation Paused

**Change:** <change-name>
**Schema:** <schema-name>
**Progress:** 4/7 tasks complete

### Issue Encountered
<description of the issue>

**Options:**
1. <option 1>
2. <option 2>
3. Other approach

What would you like to do?
```

**Guardrails**
- Keep going through tasks until done or blocked
- Always read context files before starting (from the apply instructions output)
- If task is ambiguous, pause and ask before implementing
- If implementation reveals issues, pause and suggest artifact updates
- Keep code changes minimal and scoped to each task
- Update task checkbox immediately after completing each task
- Pause on errors, blockers, or unclear requirements - don't guess
- Use contextFiles from CLI output, don't assume specific file names
- **Prefer the `opus-implementer` subagent for any task that is already decided — size is not the criterion; take inline when judgment is required. Never redispatch an escalated task unchanged.**
- **Verify a dispatched test can fail before accepting `done`** — break the behaviour, confirm red, restore.
- **Critic findings must be addressed or explicitly dismissed in the conversation before crossing a boundary (task-group complete, archive). Silent dismissal is not allowed.**
- **Wire shapes are pinned before they are consumed.** A task that first reads a resolver field adds the contract case on the resolver side first (`resolver/tests/contract`, `cd resolver && npx vitest run tests/contract -u`), then loads it in the orchestrator test via `resolve::contracts::contract("<route>/<case>")`; never a hand-typed `set_body_json` for a resolver body. See `.scratch/archive/resolver-contract-fixtures/02-workflow-and-hooks.md`.
- **Deploy at the first boundary crossing.** The first task group that changes a resolver response ends with `make deploy-vm`, the in-container version check, and a curl of the endpoint whose key set is diffed against the fixture (`jq -S keys` on both) — not at the end of the change. The VM leg proper (`make test-vm`) stays last.
- **Each implementer brief names the test binary and filter** (`cargo test -p <crate> <filter>`, `npx vitest run <path>`); the full crate suite runs once per task group, not per task.

**Fluid Workflow Integration**

This skill supports the "actions on a change" model:

- **Can be invoked anytime**: Before all artifacts are done (if tasks exist), after partial implementation, interleaved with other actions
- **Allows artifact updates**: If implementation reveals design issues, suggest updating artifacts - not phase-locked, work fluidly
