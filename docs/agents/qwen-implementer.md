# Dispatching to qwen-implementer — caller's notes

Operational notes for the **caller** (the scratch-loop main agent, or anyone
routing work to the free local model). The agent's own procedure lives in
`~/.claude/agents/qwen-implementer.md`, and the sandbox/allowlist rationale in
`~/.claude/scripts/qwen-implement.sh`. This file is the layer above both: what
to hand it, what comes back, and what has actually gone wrong.

Status: living notes. Evidence base is small (single-digit dispatches) — read
the trial counts, not the confidence of the prose. Claims here should be checked
against the round transcripts (see "Where the logs are"); the file-size claim
was retracted on 2026-07-28 when they were.

## What it is for

Free, local (`qwen3.6-35b-a3b` nvfp4 MLX via Ollama). Zero API cost, so the
routing rule is "cheapest capable model first". It is capable of mechanical,
well-specified, test-surfaced work. It is not capable of design judgment, and
the caller is not supposed to hope otherwise — an under-specified dispatch
returns something plausible rather than a question.

## The size bound — RETRACTED (2026-07-28, from the transcripts)

An earlier revision of this file said the dispatch is "bounded by its worst
file" and that a 741-line test file is a hostile surgical-edit target. **The
round transcripts do not support that, and two of the supporting facts were
wrong.** Read this section before acting on any file-size heuristic.

Evidence: `~/.claude/projects/-Users-mazhewitt-radiobox-search-resolver/`
sessions `4f125ce9` (dispatch 1) and `42a3a6c8` (dispatch 2), plus the caller's
subagent transcripts under
`~/.claude/projects/-Users-mazhewitt-radiobox-search/83537250-*/subagents/`.

**1. Neither round hit the wrapper's timeout.** Both died on the *caller's*
`Bash` tool timeout, which was set below the wrapper's own budget:

| Round | Killed by | At | `QWEN_IMPLEMENT_TIMEOUT_SECS` |
|---|---|---|---|
| Dispatch 1, green | caller `Bash` default | **120s** (`Exit code 143 — timed out after 2m 0s`) | 900s, never reached |
| Dispatch 2, green | caller `Bash` `timeout: 600000` | **600s** (`Exit code 143 — timed out after 10m 0s`) | 900s, never reached |

So "the wrapper timeout" was never the binding constraint, and the open
question "would raising `QWEN_IMPLEMENT_TIMEOUT_SECS` help?" was aimed at the
wrong knob. **Give the `Bash` call a timeout ≥ the wrapper's**, or the wrapper's
supervision (clean kill, exit 124, the explicit timeout message) is bypassed and
you get an unattributed SIGTERM instead.

**2. The test file was 496 lines when qwen was dispatched into it, not 741.**
The dispatch prompt states `(496 lines)`; 741 is the size *after* the work
landed. The hostile-large-file framing was retrospective inflation.

**3. Where dispatch 2's time actually went.** Two mechanisms, neither of them
file size:

- **`Edit` old-string mismatches → sandbox-denied recovery thrash.** 4 failed
  `Edit` calls ("String to replace not found"), then ~4.5 minutes of whitespace
  forensics — `cat -A`, `xxd`, `hexdump`, `sed -i`, `head`/`tail` splicing,
  `python3` heredocs. **12 of the round's 22 tool errors were permission
  denials**, because none of those commands are in the wrapper's allowlist and
  redirections outside the workdir are blocked. The model is not failing to
  edit; it is failing to *recover* from a failed edit, because every fallback it
  reaches for is denied. It eventually got there by writing files with `Write`
  and `cat`-ing them together.
- **One 446-second generation that produced no tool call.** At 06:20:35 →
  06:28:01 a single assistant turn ran 7m26s and terminated at
  `output_tokens: 32000` — the output cap — entirely inside a thinking block.
  That is a runaway think, and it burned 74% of the round's remaining budget.
  This is the same shape as the 2026-07-27 43-minute runaway.

Permission denials dominate the error profile in **every** logged round, not
just this one (the 2026-07-27 runaway: **527 of 532** tool errors were
denials). That is the single biggest lever available.

**4. There is no prompt caching on the local endpoint** (`cache_read_input_tokens: 0`
on every message). Dispatch 2 re-prefilled ~73k tokens on each of 149 assistant
turns — 8.5M input tokens for 96k output. Cost is driven by *turn count*, and
thrash multiplies it. Any size effect is mediated by context growth, not by the
size of the file being edited.

This is consistent with the 2026-07-27 six-trial result already on record
(6/6 correct surgical edits; the largest target, `zone.ts` at 619 lines, was the
fastest and cleanest pass, the smallest the messiest). **File size does not
predict edit quality or round duration.** Turn count and recovery-path denials do.

## Observed results (2026-07-28, issue 07 task zero)

| # | Shape | Files | Outcome |
|---|---|---|---|
| 1 | Greenfield module + greenfield test file | `brandEpisode.ts` (173, new), `brandEpisode.test.ts` (303, new, 12 cases) | **Usable.** Correct module, correct tests, two defects (below). Red round `EXIT:0` in 109s; green round killed at the caller's 120s Bash default, after the work had landed. |
| 2 | Surgical edit + additions to an existing test file | `cascade.ts` (187), `resolverModule.test.ts` (496 at dispatch) | **Partly usable.** Red round `EXIT:0` in 6m32s — the 4 new tests were written and failing for the right reason, 16 existing tests untouched and green. Green round killed at the caller's 600s Bash timeout with `cascade.ts` half-edited; caller finished the wiring. |

Note what this table says once the timeouts are attributed correctly: **the
surgical-edit round succeeded.** It was the follow-on implementation round that
was cut off, and it was cut off by a caller-side clock, mid-way through a
32k-token thinking runaway.

Practical reading: **being killed by a clock is qwen's normal failure mode.**
Plan the dispatch so a kill is survivable — greenfield artifacts survive it (the
file is either there or it isn't), mid-file edits do not. That is a checkpointing
argument, not a file-size argument.

## Reviewing what comes back

It self-verifies now (typecheck + test runners are allowlisted), and a green
report is genuine. It is still not sufficient. Both defects below passed
typecheck, passed the suite, and passed qwen's own review:

1. **Wall-clock time bombs in fixtures.** It wrote
   `available_until: '2026-08-26T18:00:00+01:00'` — a hardcoded absolute date
   about a month out. The happy-path test would have silently become the
   *expired* test after that date. Fixed to clock-derived constants
   (`Date.now() + 30 * 86_400_000`). **Grep every new test file for absolute
   dates.**
2. **Process-global state leaked on the failure path.** An env-var override
   test deleted `process.env.RADIOBOX_PROGRAMMES_BASE_URL` only after the
   assertion, so a failure would poison every later test in the file. Fixed
   with `try`/`finally` + `vi.resetModules()`. **Check that any test mutating
   env, globals, or module registry restores in `finally`.**

Both are the same class: correct-today tests that decay. Add to the existing
diff-size gate in the agent definition (which catches formatting churn) a
**fixture-durability** pass — dates, env, `global.fetch` spies, module mocks.

## Dispatch checklist

- Narrowest workdir that contains the change (`<repo>/resolver`, not the repo
  root) — measured 2026-07-27, dispatching at the root made it follow
  `CLAUDE.md`'s graphify convention and dirty four generated files.
- **Dispatch foreground with `timeout: 600000`** (the Bash tool's maximum). The
  wrapper's per-round cap was lowered to 540s on 2026-07-28 so its clock always
  fires first — you get exit 124 and an "exceeded Ns" message instead of an
  unattributed SIGTERM. Both 2026-07-28 failures were the caller's Bash clock
  firing first (at 120s, then 600s) while the wrapper's then-900s cap was never
  reached. Do not raise `QWEN_IMPLEMENT_TIMEOUT_SECS` for a foreground call — it
  cannot help, because 600000 ms is a hard harness ceiling on the Bash tool. If
  a round needs longer, background it and poll the output file in-turn.
- ~~Every file in the dispatch under ~400 lines~~ — retracted, see above. Size
  is not the variable. What matters: keep the *turn count* low (paste the
  interfaces, name the commands) and prefer dispatch shapes where a mid-round
  kill leaves usable artifacts.
- The check command *and* the test command, spelled out. It has none of your
  context and will not guess (`npm run typecheck`, then
  `npx vitest run <path>` with cwd `resolver/`).
- The interfaces it must match, pasted, not referenced.
- Verbatim: "Finish the task within your turn — never end your turn waiting for
  a background task notification; poll the output file in-turn instead."
  (Both qwen-implementer and Sonnet subagents have stalled on exactly this; one
  `SendMessage` resume per stall is the recovery.)
- Working copy committed before dispatch — it has `rm` and edit rights, and
  `jj restore` only reaches back to your last commit.

## Escalation

One retry, escalating the tier (qwen → Sonnet). Do not go higher: a task that
defeats Sonnet is a signal about the task, not a budget problem. When qwen
times out on a mixed dispatch, the cheap recovery is usually **not** a resume —
it is to keep the greenfield artifacts it produced and do the surgical edit
yourself, which is typically 10–20 lines.

## Where the logs are

Every qwen round is a headless `claude -p` session and Claude Code persists its
full transcript, unprompted, at:

```
~/.claude/projects/<slugified-workdir>/<session-id>.jsonl
```

The workdir slug is the *dispatch workdir*, so a round dispatched at
`/Users/mazhewitt/radiobox-search/resolver` lands in
`-Users-mazhewitt-radiobox-search-resolver/`, **not** under the repo's own
project dir — which is why these looked missing. The caller's own reasoning and
the wrapper's stdout/exit code live separately, in the dispatching session's
`subagents/agent-*.jsonl`.

Nothing new needs to be captured. What was missing is the **pointer**: record
the qwen `session_id` (the wrapper prints it in its JSON, and the agent already
stashes it in `scratchpad/session_id.txt` for the resume) in the dispatch
report, so a later reader can find the round without grepping every project dir.
The scratchpad is session-scoped and does not survive.

Useful reductions over a transcript: count `is_error` tool results and how many
say "requires approval"/"blocked" (denial thrash), look for assistant messages
with `output_tokens >= 30000` (runaway thinking), and print inter-event gaps
over 60s (where the wall clock actually went).

## Open questions for whoever picks this up

1. ~~Is the 400-line bound the right variable at all?~~ **Answered
   2026-07-28: no.** See the retraction above. The
   `oversized-source-files-qwen-eligibility` programme's stated rationale —
   "shrinking files widens what qwen can service" — rests on a bound that the
   evidence does not support. The decomposition may still be worth doing for
   human/graphify navigability, but it should be re-justified on those grounds,
   and `.claude/skills/scratch-loop/SKILL.md:44` still states the retired bound
   verbatim and needs correcting.
2. ~~Widen the allowlist to cover edit recovery.~~ **Applied 2026-07-28.**
   `sed -n`, `head`, `tail`, `cat`, `grep`, `rg`, `wc`, `diff`, `xxd`, `od`,
   `hexdump`, `ls`, `file` are now allowlisted in `qwen-implement.sh`;
   `sed -i`/`perl -i` explicitly denied. Also set `--tools` to
   Read/Glob/Grep/Edit/Write/Bash (the round only ever used four of those, so
   this is a per-turn token saving, not a behaviour change — there is no prompt
   caching on the local endpoint). Note the side effect: with these allowed,
   in-workdir shell redirection becomes a working write path, so a file can
   change without an `Edit` call — the `jj diff --stat` gate still catches it.

   A **better denial message** was built and measured first, and rejected:
   a `PreToolUse` hook returning `permissionDecision: deny` with recovery
   instructions, 3 trials each against the stock message. Verbose guidance that
   enumerated the allowed commands was **2.4× slower** (40.3s vs 16.7s mean,
   7.3 vs 4.7 turns) and invited route-arounds — the model tried
   `npx -y ts-node --eval "<script>"` to smuggle a script through the permitted
   `npx` prefix, which it never attempted without the hint. A terse "shell
   unavailable, use Read, don't retry" message was within noise. Don't rebuild
   it. Caveat: the trial task always had a working `Read` fallback, which the
   real failing round did not — the denials there were downstream of `Edit`
   itself failing.
3. **Cap or detect runaway thinking.** One turn in dispatch 2 ran 7m26s and hit
   the 32k output cap with no tool call. There is no per-turn bound, only the
   wall-clock one; a mid-round detector ("no tool call in N minutes") would
   convert a silent burn into a fast retry.
4. **Is there a per-dispatch file-count / turn-count effect?** With caching off
   (`cache_read_input_tokens: 0` throughout), each turn re-prefills the whole
   transcript, so duration is superlinear in turn count. Worth measuring
   directly — turns, not lines, is the candidate predictor.
5. **Fixture durability could be mechanised** rather than reviewed — a lint or
   a test that fails on absolute date literals inside `resolver/tests/` would
   remove the highest-frequency review finding from the human/caller loop.

## See also

- `.claude/skills/scratch-loop/SKILL.md` — the routing rule and retry policy.
- `.scratch/oversized-source-files-qwen-eligibility/01-decompose-oversized-source-files.md`
  — the programme premised on the 400-line bound (see open question 1).
