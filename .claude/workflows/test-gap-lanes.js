export const meta = {
  name: 'test-gap-lanes',
  description: 'Write the missing tests for spec scenarios in parallel jj workspaces (lanes): implement, check clause by clause, mutation-test and commit each unit in its lane; the main session folds the lanes into main',
  whenToUse: 'Run with Workflow({name:"test-gap-lanes", args:{today:"YYYY-MM-DD", linksDir:"<abs dir outside the repo>", lanes:[{name, dir, units:[{id, ticket, capability, scenarios:["<capability>/<slug>", ...]}]}], coAuthor?:"..."}}). Each lane dir is a jj workspace created off main beforehand (own target dir, resolver/node_modules present). Lanes run in parallel, units within a lane in series. Nothing is landed on main: afterwards rebase each lane stack onto main, run spec_trace.py apply/promote on the links files, scan --update-baseline, gen_test_gaps.py, make test-local. See .scratch/spec-traceability/SUMMARY.md.',
  phases: [
    { title: 'Implement', detail: 'opus writes the tests for one unit in its lane; no tags, no ledger' },
    { title: 'Verify', detail: 'component test suite + clause-by-clause critic, then mutation alone' },
    { title: 'Fix', detail: 'one retry on confirmed findings or inert tests; re-verify' },
    { title: 'Seal', detail: 'commit the unit in the lane, or park it' },
  ],
}

const TODAY = (args && args.today) || 'UNKNOWN-DATE'
const LANES = (args && Array.isArray(args.lanes)) ? args.lanes : []
const LINKS_DIR = (args && args.linksDir) || ''
const CO_AUTHOR = (args && args.coAuthor) || 'Claude Opus 5.5 (1M context) <noreply@anthropic.com>'
const MAIN = '/Users/mazhewitt/projects/radiobox'
if (!LANES.length || !LINKS_DIR) throw new Error('args.lanes and args.linksDir are required')

const rails = lane => `
SAFETY RAILS (non-negotiable): you work ONLY in the jj workspace ${lane.dir} (a secondary workspace of the radiobox repo: it has .jj and no .git, so git commands fail there; use jj). Never read-modify anything under ${MAIN} (the primary checkout; another run is using it) and never cd there. Other lanes are running in sibling workspaces at the same time: never touch them. Never deploy anything (no make deploy-*/update-*/pair-*, no ansible playbook), never touch the Pi, the Mac Studio services or the NAS, never push, never move a bookmark, never run jj rebase/abandon/restore/undo/squash. Do not run make test-local (it is run once on main after the lanes are folded in; concurrent full gates collide). Never pipe a test command into tail/head: redirect to a file, check $?, then read the file. Finish within your turn; never end your turn waiting on a background task.`

const READ_ONLY = lane => `
READ-ONLY: do not edit, create or delete any file in ${lane.dir} and do not run tests or builds there (a test run is using the tree). Reason from the code. Scratch work goes in a temp directory outside every workspace.`

const UNIT_RULES = `
RULES FOR A TEST-GAP UNIT
(a) The code is believed to implement each scenario already; this unit adds the test that proves it. For each scenario read its text in openspec/specs/<capability>/spec.md and its entry in .scratch/spec-traceability/TEST-GAPS.md ("Unproven", "Implemented at", "Test goes in", "Why it is a gap").
(b) Tests only. No change to production behaviour. A visibility or test-seam change is allowed when there is no other way to observe the behaviour, and must be named in the report.
(c) A scenario counts as proven only when the test sets up every WHEN condition and asserts every THEN/AND clause. Where existing tests already assert some clauses, extend that test or add one beside it so that ONE named test (or a named set you list) covers every clause.
(d) If an honest test is RED on unchanged code, the scenario is an out-trade, not a test gap: do not bend the test and do not change the code. Remove that test from the diff and set the scenario aside with kind "out-trade" and the evidence (what the scenario says, what the code does, file:line). Set aside with kind "hardware" a scenario that can only be proven on real hardware or a live model, and with kind "partial" one whose every clause cannot be asserted offline. Carry on with the unit's other scenarios.
(e) Where the tests go: a dedicated test file (crates/*/tests/*.rs, a *_tests.rs sibling module, resolver/tests/**, satellite/tests/**, deploy/_lib/tests/**, scripts/tests/**). Prefer the file TEST-GAPS.md names. Do not grow an inline #[cfg(test)] block in a production source file: production files have a size gate (800 lines, or baseline + 100). If TEST-GAPS.md names only a directory, add a NEW file there named for the capability AND the behaviour under test (audio_duck_on_wake_chime.rs, not audio_duck_on_wake.rs): another lane may be creating a file for the same capability at the same time, and two new files with one name collide at the merge. Reuse a file an earlier unit of THIS lane created (it is in this workspace's history) when it fits. Do not add tests to any other existing test file: other lanes are editing other test files in parallel, each named file belongs to one lane, and the lanes are merged afterwards. Keep edits to shared test helpers additive and small for the same reason. CODING_STANDARDS.md binds test code too.
(f) Do NOT add "spec:" tag comments, and do NOT edit traceability/, .scratch/, openspec/, CLAUDE.md or anything under contracts/resolver/. Tags and ledger rows are written on main afterwards from the links file. Never hand-type a resolver response body in an orchestrator test: load it with resolve::contracts::contract("<route>/<case>") and vary it with .with_field/.adding_field/.without_field.
(g) A new satellite/src/*.py module must be added to py-modules in satellite/pyproject.toml. Deployment-file tests follow deploy/TESTING.md and never run a playbook.
(h) Never run cargo fmt in any form (not --all, not -p, not on a file): the workspace is not fmt-clean and it rewrites dozens of unrelated files, which loses the unit. Match the surrounding style by hand. For the same reason never run a formatter or a lint --fix over the resolver, the satellite or the deploy tree.
(i) No fixed sleeps to wait for an effect (CODING_STANDARDS.md, "no wall-clock synchronisation"): poll the condition against a bounded deadline. Eight lanes share this machine, so a test that depends on timing will fail under load.
(j) Before you start, run "jj status": the working copy should be empty. If it is not, look at what is there. The run can be paused and resumed, which restarts an interrupted agent with no warning, so files that belong to THIS unit's scenarios are an earlier attempt at this unit: continue from them, and first put back any production file whose change is not a test seam you can name (jj file show -r @- <path> > <path>). If the working copy holds work that is not this unit's, return status "blocked" and say what is there; do not clean it up.
(k) Test commands in this workspace: Rust "cargo test -p <crate> ..." (own target dir, first build is slow); resolver "cd resolver && npx vitest run <file>"; satellite "cd satellite && uv run pytest <file>"; deploy and scripts tests "python3 -m pytest <file>" or the runner the neighbouring tests use.
(l) The test must be run by "make test-local", or it proves nothing later. Legs that already pick a new file up by themselves: cargo test (crates/**), vitest (resolver/tests/**), "python3 -m unittest discover -s deploy/_lib/tests" (unittest-style tests only, standard library plus what that directory already imports), "uv run pytest tests/" in satellite/, and "uv run --no-project --with pytest pytest deploy/satellite/tests". A file under scripts/tests/ is run only if deploy/test-all.sh names it: add a leg there beside the existing ones, say so in the report, and use only what that leg provides. Run your test through the leg's own command before you report.`

const linksPath = u => `${LINKS_DIR}/${u.id}.json`

const IMPL = {
  type: 'object',
  properties: {
    status: { type: 'string', enum: ['done', 'nothing-proven', 'blocked'] },
    summary: { type: 'string' },
    linked: { type: 'array', items: { type: 'object', properties: { scenario: { type: 'string' }, tests: { type: 'array', items: { type: 'string' } } }, required: ['scenario', 'tests'] } },
    setAside: { type: 'array', items: { type: 'object', properties: { scenario: { type: 'string' }, kind: { type: 'string', enum: ['out-trade', 'hardware', 'partial'] }, evidence: { type: 'string' } }, required: ['scenario', 'kind', 'evidence'] } },
    filesChanged: { type: 'array', items: { type: 'string' } },
    productionChanges: { type: 'string' },
    focusedCommand: { type: 'string' },
    suiteCommand: { type: 'string' },
    rebuttals: { type: 'string' },
  },
  required: ['status', 'summary', 'linked', 'setAside', 'filesChanged', 'focusedCommand', 'suiteCommand'],
}
const GATE = {
  type: 'object',
  properties: { green: { type: 'boolean' }, exitCode: { type: 'integer' }, cause: { type: 'string', enum: ['none', 'code', 'environment'] }, tail: { type: 'string' } },
  required: ['green', 'exitCode', 'cause', 'tail'],
}
const FINDINGS = {
  type: 'object',
  properties: {
    findings: { type: 'array', items: { type: 'object', properties: { title: { type: 'string' }, scenario: { type: 'string' }, file: { type: 'string' }, severity: { type: 'string', enum: ['blocker', 'major', 'minor'] }, evidence: { type: 'string' }, fix: { type: 'string' } }, required: ['title', 'severity', 'evidence'] } },
  },
  required: ['findings'],
}
const MUTATION = {
  type: 'object',
  properties: {
    allTestsObserveDefect: { type: 'boolean' },
    results: { type: 'array', items: { type: 'object', properties: { test: { type: 'string' }, scenario: { type: 'string' }, mutation: { type: 'string' }, wentRed: { type: 'boolean' }, restoredGreen: { type: 'boolean' }, counts: { type: 'boolean' }, note: { type: 'string' } }, required: ['test', 'mutation', 'wentRed', 'restoredGreen', 'counts'] } },
    treeRestoredByteIdentical: { type: 'boolean' },
  },
  required: ['allTestsObserveDefect', 'results', 'treeRestoredByteIdentical'],
}
const RESOLUTION = {
  type: 'object',
  properties: { items: { type: 'array', items: { type: 'object', properties: { id: { type: 'integer' }, outcome: { type: 'string', enum: ['fixed', 'rebutted', 'open'] }, why: { type: 'string' } }, required: ['id', 'outcome'] } } },
  required: ['items'],
}
const SEAL = {
  type: 'object',
  properties: { commit: { type: 'string' }, parked: { type: 'boolean' }, treeClean: { type: 'boolean' }, linksFileOk: { type: 'boolean' }, note: { type: 'string' } },
  required: ['parked', 'treeClean'],
}

function implPrompt(lane, u, retry) {
  return `Write the missing tests for one test-gap unit of the radiobox repo, in the jj workspace ${lane.dir}.
Unit ${u.id}, capability ${u.capability}, work order .scratch/spec-trace-followups/${u.ticket}. Scenarios:
${u.scenarios.map(s => `- ${s}`).join('\n')}
${UNIT_RULES}
${retry ? `\nTHIS IS A RETRY. Your earlier attempt is still in the working copy (jj diff). Address every point below; where a finding is wrong on the evidence, say so in \`rebuttals\` rather than changing the test. If a scenario cannot be made to hold, set it aside instead.\n${retry}\n` : ''}
WHEN THE TESTS PASS: for each test, break the production code it claims to prove, watch it go red, restore the file byte-for-byte, watch it go green (a test that has not been seen to fail does not count). Then write the links file ${linksPath(u)} (create the directory if needed; it is outside the repo on purpose) with ONLY the proven scenarios:
{"capability": "${u.capability}", "chunk": "${u.id}", "rows": [{"scenario_id": "<capability>/<slug>", "verdict": "linked", "tests": [{"file": "<repo-relative path>", "test_name": "<Rust or Python: the test function name alone, no path or module prefix. vitest: the title string of the it()/test() call exactly as written in the source, WITHOUT the describe titles; for a templated title give the template text as written. Shell: the name of the test function if the script declares one per case (name() or function name); if it is one script of inline checks, give "" (a whole-file proof) with line 1>", "line": <line of the test declaration>}], "reason": "<one line: which clauses the test asserts>"}]}
The tagging tool finds a vitest test by its it()/test() line, and cannot see an it.each whose table spans several lines: for a test you link, write a for-loop over the cases with an ordinary it() call inside, not a multi-line it.each. Check the links file parses with "python3 -m json.tool". If no scenario is proven, write no links file and leave the working copy with no changes (remove what you added by hand, file by file).
Do NOT commit and do not run any jj command that changes history. Return: status ("done" if at least one scenario is proven and its tests are in the working copy; "nothing-proven" if every scenario was set aside; "blocked" if the workspace itself is broken), linked (scenario + test names), setAside (scenario, kind, evidence), filesChanged, productionChanges (empty string if none), focusedCommand (runs just the new tests, from ${lane.dir}), suiteCommand (runs the whole test suite of the component the diff touches, e.g. "cargo test -p radiobox-orchestrator", "cd resolver && npx vitest run", "cd satellite && uv run pytest tests/ -q", from ${lane.dir}).${rails(lane)}`
}

function gatePrompt(lane, u, impl) {
  return `Run one test suite and report. In ${lane.dir} run exactly: ${impl.suiteCommand} — redirected to a log file outside the workspace, then echo the exit code. Unit ${u.id}. Do not edit anything. If it fails, read the log and say which tests failed. cause = "code" when a failing test is one the uncommitted diff (jj diff) added or touches, or exercises code the diff changed; cause = "environment" when the failure is a timeout, a port clash, a missing tool or a test with no relation to the diff (name it); if a single unrelated test failed, re-run just that test once and report whether it passes alone. Return green, exitCode, cause and the last 40 lines.${rails(lane)}`
}

function criticPrompt(lane, u, impl) {
  return `Review the uncommitted change in the jj workspace ${lane.dir} ("jj diff" there). It is a test-gap unit: it adds tests for behaviour the code already has. The implementer claims these scenarios are now proven, by these tests:
${JSON.stringify(impl.linked)}
For each claimed scenario read its text in ${lane.dir}/openspec/specs/<capability>/spec.md and check:
(1) the named test sets up every WHEN condition and asserts EVERY THEN/AND clause; name each clause that is not asserted (major: the link would claim more than the test proves);
(2) would the test still pass if the production behaviour were absent: name the exact double or fixture that cannot see it;
(3) is a test bent to pass: does it assert what the code does where the scenario says something else? That is a blocker; the scenario must be set aside as an out-trade;
(4) did the diff change production behaviour? Anything beyond a visibility or test-seam change is major. Production changes the implementer reported: ${impl.productionChanges || '(none)'};
(5) does the diff add "spec:" tags, or edit traceability/, .scratch/, openspec/ or contracts/resolver/, or hand-type a resolver response body? Each is major.
Also check the scenarios set aside: ${JSON.stringify(impl.setAside)} — if the evidence for an "out-trade" is wrong (the code does do what the scenario says), say so as a minor finding.
Return only evidence-backed findings (file:line + what is unproven). Put the scenario id in \`scenario\`. Empty findings is a valid answer.${READ_ONLY(lane)}${rails(lane)}`
}

function mutationPrompt(lane, u, impl) {
  return `Mutation-test the NEW tests in the jj workspace ${lane.dir} (diff: "jj diff" there). You are the only agent using this workspace right now. Unit ${u.id}. Claimed: ${JSON.stringify(impl.linked)}. The diff is tests only, so there is no changed production line to mutate. For each claimed test: find the production branch that implements the scenario clause the test asserts, delete or invert it, run the focused command (${impl.focusedCommand}), confirm RED, restore the file BYTE-IDENTICALLY (copy the original aside outside the workspace first, cmp after), confirm GREEN. One mutation per distinct clause a test claims. A test that stays green when the code it claims to prove is broken is inert: report it with wentRed=false and counts=true. Set counts=false, with a note saying why, for a mutation that says nothing about the test: an equivalent mutant (a second guard still enforces the behaviour), a branch that is not on the test's path, or a clause the test does not claim. allTestsObserveDefect is true when every claimed clause has at least one mutation with wentRed=true and no result has wentRed=false with counts=true. Leave the tree exactly as you found it: "jj diff --stat" before and after must be identical.${rails(lane)}`
}

// An agent can die mid-stream (the CLI reports "computer went to sleep" under load). A dead
// seal agent used to stop its whole lane; retry once, telling the retry what may be half-done.
async function tryAgent(prompt, opts, again) {
  const r = await agent(prompt, opts)
  if (r) return r
  log(`${opts.label}: agent returned nothing, retrying once`)
  return agent(`${again}\n\n${prompt}`, { ...opts, label: `${opts.label}:again` })
}
const AGAIN = {
  impl: 'NOTE: an earlier agent working on this unit died part-way. Its partial work may be in the working copy ("jj diff"): continue from it instead of starting over. Rule (j) (empty working copy at the start) does not apply to this attempt.',
  fresh: 'NOTE: an earlier agent given this task died before answering. Do it afresh.',
  mutation: 'NOTE: an earlier mutation agent died part-way and may have left a production file mutated. First run "jj diff --stat": the diff should hold only the unit\'s test files. Put any other changed file back with: jj file show -r @- <path> > <path>. Then do the task afresh.',
  seal: 'NOTE: an earlier agent given this task died part-way. First run "jj status" and "jj log -r @- --no-graph": if the commit for this unit already exists and the working copy is empty, do NOT commit again; check the links file and report that commit.',
}

async function verify(lane, u, impl, prior) {
  let gate, confirmed = []
  if (!prior) {
    const [g, c] = await parallel([
      () => tryAgent(gatePrompt(lane, u, impl), { schema: GATE, phase: 'Verify', label: `suite:${u.id}`, model: 'sonnet', effort: 'low' }, AGAIN.fresh),
      () => tryAgent(criticPrompt(lane, u, impl), { schema: FINDINGS, phase: 'Verify', label: `critic:${u.id}`, agentType: 'critic', model: 'opus', effort: 'medium' }, AGAIN.fresh),
    ])
    gate = g
    // a failed critic is not a pass
    confirmed = c ? (c.findings || []).filter(f => f.severity !== 'minor') : [{ title: 'critic returned nothing', severity: 'major', evidence: 'the critic agent failed; re-check every claimed scenario clause by clause' }]
  } else {
    const [g, res] = await parallel([
      () => tryAgent(gatePrompt(lane, u, impl), { schema: GATE, phase: 'Verify', label: `suite-2:${u.id}`, model: 'sonnet', effort: 'low' }, AGAIN.fresh),
      () => tryAgent(`A retry was made to address these confirmed findings on the uncommitted change in the jj workspace ${lane.dir} ("jj diff" there). For EACH (echo its \`id\`), decide from the current code whether it is now fixed, credibly rebutted (the implementer's rebuttal below is correct on the evidence), or still open. A finding about a scenario the implementer has since set aside (it is no longer in the claimed list) is fixed. Judge only these findings.
Findings:\n${JSON.stringify(prior.confirmed.map((f, id) => ({ id, ...f })))}
${prior.inert.length ? `Tests previously found inert under mutation: ${JSON.stringify(prior.inert)}\n` : ''}Now claimed: ${JSON.stringify(impl.linked)}\nImplementer summary:\n${impl.summary}\nImplementer rebuttals:\n${impl.rebuttals || '(none)'}${READ_ONLY(lane)}${rails(lane)}`,
        { schema: RESOLUTION, phase: 'Verify', label: `resolution:${u.id}`, agentType: 'critic', model: 'opus', effort: 'medium' }, AGAIN.fresh),
    ])
    gate = g
    const resolved = new Set((res?.items || []).filter(i => i.outcome !== 'open').map(i => i.id))
    confirmed = prior.confirmed.filter((f, id) => !resolved.has(id))
  }
  const gateOk = !!gate && (gate.green || gate.cause === 'environment')
  const mutation = gateOk
    ? await tryAgent(mutationPrompt(lane, u, impl), { schema: MUTATION, phase: 'Verify', label: `mutation${prior ? '-2' : ''}:${u.id}`, model: 'sonnet', effort: 'medium' }, AGAIN.mutation)
    : null
  const inert = (mutation?.results || []).filter(r => !r.wentRed && r.counts !== false)
  // the per-result list decides; allTestsObserveDefect is the agent's own summary and has been wrong both ways
  const pass = gateOk && !!mutation && (mutation.results || []).some(r => r.wentRed) && inert.length === 0 && confirmed.length === 0
  return { pass, gate, mutation, inert, confirmed }
}

const retryNote = v => [
  v.gate && !v.gate.green && v.gate.cause === 'code' ? `The component suite is red (exit ${v.gate.exitCode}):\n${v.gate.tail}` : '',
  v.confirmed.length ? `Confirmed critic findings:\n${v.confirmed.map(f => `- [${f.severity}] ${f.scenario || ''} ${f.title}: ${f.evidence}${f.fix ? ` (suggested: ${f.fix})` : ''}`).join('\n')}` : '',
  v.inert.length ? `Inert tests (stayed green under mutation): ${v.inert.map(r => `${r.test} [${r.mutation}]`).join('; ')} — rewrite so each observes the behaviour, or set the scenario aside.` : '',
  v.gate && v.mutation === null && v.gate.cause !== 'code' && !v.gate.green ? '' : '',
].filter(Boolean).join('\n\n')

function sealPrompt(lane, u, impl, v) {
  return `Commit one finished test-gap unit in the jj workspace ${lane.dir}. Unit ${u.id} (${u.capability}). Run "jj diff --stat" there first.
1. Check the links file ${linksPath(u)}: it must parse as JSON, have capability "${u.capability}", and its rows must be exactly these scenarios with verdict "linked": ${JSON.stringify(impl.linked.map(l => l.scenario))}. For each row confirm the file exists in the workspace and the test name appears in it at or near the given line; correct a wrong line number in the links file. If it is missing or lists other scenarios, rewrite it from this data: ${JSON.stringify(impl.linked)} (look the line numbers up). Set linksFileOk.
2. Confirm the diff touches nothing under traceability/, .scratch/, openspec/ or contracts/resolver/ and adds no line matching "spec: <capability>/<slug>". Also confirm every file in the diff is one of these or a test helper beside them: ${JSON.stringify(impl.filesChanged)}; a diff that touches many unrelated files (a formatter ran) must not be committed. In any of these cases do not commit: return parked=false, commit="" and say what you found in note.
3. Commit everything in the working copy as ONE commit: jj commit -m "<message>" where the message is: first line "test(${u.capability}): prove ${impl.linked.length} scenario${impl.linked.length === 1 ? '' : 's'} (.scratch/spec-trace-followups/${u.ticket}, unit ${u.id})"; then a blank line; then one line per scenario "- <scenario id>: <test name>"; then, if any, "Set aside: <scenario id> (<kind>)" lines for ${JSON.stringify(impl.setAside.map(s => ({ scenario: s.scenario, kind: s.kind })))}; then "Mutation-tested: ${(v.mutation?.results || []).length} mutations, all red."; then a blank line and the final line "Co-Authored-By: ${CO_AUTHOR}". Do not move any bookmark.
4. Run "jj status": the working copy must now be empty. Return commit (the short commit id of the new commit, from "jj log -r @- --no-graph -T 'commit_id.short()'"), parked=false, treeClean, linksFileOk.${rails(lane)}`
}

function parkPrompt(lane, u, why) {
  return `A test-gap unit did not pass verification and must be set aside without losing the work. In the jj workspace ${lane.dir}: run "jj diff --stat". If the working copy has changes: (1) note the parent: jj log -r @- --no-graph -T 'change_id.short()'; (2) jj describe -m "PARKED ${u.id} (${u.capability}): not landed, see the run report" ; (3) jj new <that parent change id> — this leaves the parked work as a side commit and gives a clean working copy on the lane's last good commit. If the working copy has no changes, do nothing. Then delete the links file ${linksPath(u)} if it exists (rm, it is outside the repo). Run "jj status" and confirm the working copy is empty. Return parked=true, treeClean, commit (the short commit id of the parked commit, or "" if there was nothing to park), note (one line). Why it is parked: ${String(why).slice(0, 1500)}${rails(lane)}`
}

async function runUnit(lane, u) {
  let impl = await tryAgent(implPrompt(lane, u, ''), { schema: IMPL, phase: 'Implement', label: `impl:${u.id}:${u.capability}`, agentType: 'general-purpose', model: 'opus', effort: 'low' }, AGAIN.impl)
  if (!impl) return { unit: u.id, lane: lane.name, capability: u.capability, ticket: u.ticket, status: 'failed', why: 'implementer returned nothing', scenarios: u.scenarios }
  if (impl.status !== 'done' || !impl.linked.length) {
    const p = await tryAgent(parkPrompt(lane, u, `implementer status ${impl.status}: ${impl.summary}`), { schema: SEAL, phase: 'Seal', label: `clean:${u.id}`, model: 'sonnet', effort: 'low' }, AGAIN.seal)
    return { unit: u.id, lane: lane.name, capability: u.capability, ticket: u.ticket, status: impl.status === 'blocked' ? 'blocked' : 'nothing-proven', linked: [], setAside: impl.setAside, summary: impl.summary, parkedCommit: p?.commit || '', treeClean: p?.treeClean }
  }
  let v = await verify(lane, u, impl, null)
  let rounds = 1
  if (!v.pass) {
    const note = retryNote(v) || `Verification did not pass: suite ${JSON.stringify(v.gate)}; mutation ${v.mutation ? 'ran' : 'did not run'}.`
    const second = await tryAgent(implPrompt(lane, u, note), { schema: IMPL, phase: 'Fix', label: `fix:${u.id}:${u.capability}`, agentType: 'general-purpose', model: 'opus', effort: 'medium' }, AGAIN.impl)
    rounds = 2
    if (second && second.status === 'done' && second.linked.length) {
      impl = second
      v = await verify(lane, u, impl, v)
    } else {
      if (second) impl = { ...second, linked: [] }
      v = { ...v, pass: false }
    }
  }
  if (!v.pass || !impl.linked.length) {
    const why = retryNote(v) || impl.summary
    const p = await tryAgent(parkPrompt(lane, u, why), { schema: SEAL, phase: 'Seal', label: `park:${u.id}`, model: 'sonnet', effort: 'low' }, AGAIN.seal)
    return { unit: u.id, lane: lane.name, capability: u.capability, ticket: u.ticket, status: 'parked', rounds, why: String(why).slice(0, 2000), linked: [], claimed: impl.linked, setAside: impl.setAside, parkedCommit: p?.commit || '', treeClean: p?.treeClean }
  }
  const s = await tryAgent(sealPrompt(lane, u, impl, v), { schema: SEAL, phase: 'Seal', label: `seal:${u.id}`, model: 'sonnet', effort: 'low' }, AGAIN.seal)
  return {
    unit: u.id, lane: lane.name, capability: u.capability, ticket: u.ticket,
    status: s?.commit ? 'sealed' : 'seal-failed', rounds, commit: s?.commit || '', treeClean: s?.treeClean, linksFileOk: s?.linksFileOk, note: s?.note || '',
    linked: impl.linked, setAside: impl.setAside, productionChanges: impl.productionChanges || '',
    mutations: (v.mutation?.results || []).length, suiteGreen: !!v.gate?.green, suiteNote: v.gate && !v.gate.green ? v.gate.tail.slice(-600) : '',
    minorFindings: [],
  }
}

async function runLane(lane) {
  const out = []
  for (const u of lane.units) {
    let r
    try { r = await runUnit(lane, u) } catch (e) { r = { unit: u.id, lane: lane.name, capability: u.capability, ticket: u.ticket, status: 'failed', why: String(e).slice(0, 500), scenarios: u.scenarios } }
    out.push(r)
    log(`${lane.name} ${u.id} ${u.capability}: ${r.status}${r.linked ? ` (${r.linked.length} linked, ${(r.setAside || []).length} set aside)` : ''}`)
    // a dirty or broken lane would corrupt every later unit in it: stop the lane, keep the others going
    if (r.status === 'blocked' || r.treeClean === false || (r.status === 'seal-failed' && r.treeClean !== true)) {
      log(`${lane.name} STOPPED after ${u.id}: ${r.status}; ${lane.units.length - out.length} units not attempted`)
      for (const rest of lane.units.slice(out.length)) out.push({ unit: rest.id, lane: lane.name, capability: rest.capability, ticket: rest.ticket, status: 'not-attempted', scenarios: rest.scenarios })
      break
    }
  }
  return out
}

log(`${LANES.length} lanes, ${LANES.reduce((n, l) => n + l.units.length, 0)} units, ${LANES.reduce((n, l) => n + l.units.reduce((m, u) => m + u.scenarios.length, 0), 0)} scenarios`)
const laneResults = await parallel(LANES.map(l => () => runLane(l)))
const units = laneResults.map((r, i) => r || LANES[i].units.map(u => ({ unit: u.id, lane: LANES[i].name, capability: u.capability, ticket: u.ticket, status: 'failed', why: 'lane crashed', scenarios: u.scenarios }))).flat()
const count = s => units.filter(u => u.status === s).length
return {
  today: TODAY, linksDir: LINKS_DIR,
  totals: { units: units.length, sealed: count('sealed'), parked: count('parked'), nothingProven: count('nothing-proven'), failed: count('failed') + count('seal-failed') + count('blocked'), notAttempted: count('not-attempted'), linked: units.reduce((n, u) => n + (u.linked || []).length, 0), setAside: units.reduce((n, u) => n + (u.setAside || []).length, 0) },
  units,
}
