export const meta = {
  name: 'spec-trace',
  description: 'Link OpenSpec scenarios to the tests that prove them, audit the links, classify what is unproven, adjudicate spec-vs-code out-trades (read-only; run files only)',
  whenToUse: 'Run with Workflow({name:"spec-trace", args:{today:"YYYY-MM-DD", run:"<run name>", chunks:[{capability, chunk, count}], linkModel?:"haiku"|"sonnet", compareLinkModels?:bool, skipLink?:bool, size?:25}}). chunks comes from `python3 scripts/spec_trace.py chunks`. Plan: .scratch/spec-traceability/02-workflow-plan.md',
  phases: [
    { title: 'Link', detail: 'per chunk: find the test that proves each scenario (linked / partial / none / contradicts)' },
    { title: 'Audit', detail: 'Sonnet re-judges every link clause by clause; more than 1 in 5 rejected re-links a Haiku chunk on Sonnet' },
    { title: 'Classify', detail: 'Sonnet reads the code for everything unlinked: test-gap / out-trade / in-flight / offline-unverifiable, major or minor' },
    { title: 'Adjudicate', detail: 'Opus: defect / spec-wrong / unsure, with evidence' },
    { title: 'Refute', detail: 'Opus argues the opposite on every major and every spec-wrong verdict' },
  ],
}

// ---------------------------------------------------------------------------
// Args
// ---------------------------------------------------------------------------
const A = args || {}
const TODAY = A.today || 'UNKNOWN-DATE'            // Date is unavailable in scripts
const RUN = A.run || 'unnamed-run'
const CHUNKS = Array.isArray(A.chunks) ? A.chunks : []
const SIZE = A.size || 25
const LINK_MODEL = A.linkModel || 'sonnet'           // pilot 2026-11-21: Haiku missed a whole test suite
const COMPARE = A.compareLinkModels === true        // pilot: link on haiku AND sonnet, then stop
const SKIP_LINK = A.skipLink === true               // links.json already in place (after a compare run)
const CWD = '/Users/mazhewitt/projects/radiobox'
const RUN_DIR = `.scratch/spec-traceability/runs/${RUN}`
const TOOL = 'python3 scripts/spec_trace.py'
// Every agent() pins a model and effort so a run does not depend on the session model:
// Haiku or Sonnet links, Sonnet audits and classifies, Opus adjudicates and refutes.

const pad = n => String(n).padStart(2, '0')
const dirOf = c => `${RUN_DIR}/${c.capability}/chunk-${pad(c.chunk)}`
const tag = c => `${c.capability}#${c.chunk}`
// A chunk carries either its scenario_ids or just a count; agents fetch the scenarios themselves.
const countOf = c => (Array.isArray(c.scenario_ids) ? c.scenario_ids.length : (c.count || 0))
const listCmd = c => `${TOOL} list --capability ${c.capability} --chunk ${c.chunk} --size ${SIZE}`
const validateCmd = (c, stage, file, extra) =>
  `${TOOL} validate-rows --stage ${stage} --capability ${c.capability} --chunk ${c.chunk} --size ${SIZE}${extra ? ' ' + extra : ''} ${file}`

const RAILS = `
RULES (non-negotiable):
- Working directory: ${CWD}. You are one of many agents working on this tree at the same time.
- READ-ONLY on everything except your one output file. Do not edit, create, move or delete any other file. Do not run tests, builds, formatters, make targets, or anything that writes into the tree (concurrent test runs collide and red timing-based tests).
- Never run any \`jj\` command (every jj command snapshots the working copy; many agents doing it at once corrupts the operation log). For history use read-only git only: \`git log\`, \`git show\`, \`git blame\`.
- Never touch the Pi, the Mac Studio, the NAS or the dev VM. No ssh, no deploys, no network calls.
- Write valid JSON. Create the output directory with \`mkdir -p\` if needed. Validate your file with the command given and fix it until the validator exits 0. If the validator itself crashes (a Python traceback rather than a list of problems), say so in \`notes\` and return \`valid: false\`.
- Return only the file path and counts asked for, never the rows themselves.
- Finish the task within your turn. Never end your turn waiting for a background task notification.`

const PROVES = `
WHAT "PROVES" MEANS. A test proves a scenario only if it would FAIL when the scenario's THEN/AND outcome stopped being true, under the scenario's WHEN conditions. Judge the assertions, not the test's name and not the nouns it mentions.
- \`linked\`: one test (or up to three that together) asserts the whole outcome under those conditions.
- \`partial\`: a test asserts part of the outcome, or the outcome under narrower conditions. Say exactly which part is unproven.
- \`none\`: no test asserts it. This is an expected and useful answer; many scenarios have no test. Never stretch a loosely related test into a link. A wrong link is worse than a missing one.
- \`contradicts\`: a test asserts something that cannot be true at the same time as the scenario (the opposite outcome, a different value, a different order).`

const WHERE = `
WHERE TESTS LIVE:
- Rust (about 2,260 tests): inline \`#[cfg(test)]\` modules in \`crates/*/src/**/*.rs\`, and integration tests in \`crates/*/tests/*.rs\` (\`http_listen*.rs\` and \`http_say*.rs\` drive whole voice turns).
- Resolver (TypeScript, vitest): \`resolver/tests/{unit,integration,tiers,contract}/**/*.test.ts\`.
- Satellite (Python, pytest): \`satellite/tests/test_*.py\`.
- Scripts and deploy: \`scripts/tests/\`, \`deploy/_lib/tests/\`, \`deploy/scripts/tests/\`, \`deploy/satellite/tests/\`, \`tools/turn_audit/tests/\`.
- VM end-to-end and the verify checks: \`deploy/test-all.sh\`, \`deploy/TESTING.md\`, \`deploy/ansible/\` (verification role). A scenario whose only proof is a verify-pi / verify-vm check or a VM e2e step is \`none\` at this stage; name the check in \`reason\`.
Grep for the distinctive strings, identifiers, span names and spoken phrases in the scenario first; read only the test bodies you need. Tests sometimes cite the scenario name or the OpenSpec change in a comment, which is a strong lead but not proof.`

// ---------------------------------------------------------------------------
// Schemas (what each agent returns to the script; the rows stay in the files)
// ---------------------------------------------------------------------------
const int = { type: 'integer' }
const LINK_RET = {
  type: 'object',
  properties: { file: { type: 'string' }, valid: { type: 'boolean' }, linked: int, partial: int, none: int, contradicts: int, notes: { type: 'string' } },
  required: ['file', 'valid', 'linked', 'partial', 'none', 'contradicts'],
}
const AUDIT_RET = {
  type: 'object',
  properties: { file: { type: 'string' }, valid: { type: 'boolean' }, linked: int, nonLinked: int, audited: int, rejected: int, notes: { type: 'string' } },
  required: ['file', 'valid', 'linked', 'nonLinked', 'audited', 'rejected'],
}
const CLASSIFY_RET = {
  type: 'object',
  properties: {
    file: { type: 'string' }, valid: { type: 'boolean' },
    testGaps: int, outTrades: int, inFlight: int, offline: int, majorOutTrades: int, majorTestGaps: int, notes: { type: 'string' },
  },
  required: ['file', 'valid', 'testGaps', 'outTrades', 'inFlight', 'offline', 'majorOutTrades', 'majorTestGaps'],
}
const VERDICT_RET = {
  type: 'object',
  properties: {
    file: { type: 'string' }, valid: { type: 'boolean' },
    defects: int, specWrong: int, unsure: int,
    toRefute: { type: 'array', items: { type: 'string' } },
    majors: { type: 'array', items: { type: 'object', properties: { scenario_id: { type: 'string' }, verdict: { type: 'string' }, oneLine: { type: 'string' } }, required: ['scenario_id', 'verdict', 'oneLine'] } },
    notes: { type: 'string' },
  },
  required: ['file', 'valid', 'defects', 'specWrong', 'unsure', 'toRefute', 'majors'],
}
const REFUTE_RET = {
  type: 'object',
  properties: { file: { type: 'string' }, valid: { type: 'boolean' }, refuted: int, disagreements: { type: 'array', items: { type: 'string' } }, notes: { type: 'string' } },
  required: ['file', 'valid', 'refuted', 'disagreements'],
}

// ---------------------------------------------------------------------------
// Prompts
// ---------------------------------------------------------------------------
const linkPrompt = (c, model, file) => `You are linking OpenSpec scenarios to the tests that prove them, for capability \`${c.capability}\`, chunk ${c.chunk} (${countOf(c)} scenarios).

1. Get the scenarios: \`${listCmd(c)}\`. The output has each scenario's \`id\`, full \`text\`, its \`requirement\` name, and the requirement prose under \`requirements\` (context only; you are judging the scenarios).
2. For EVERY scenario, find the test(s) that prove it and give one verdict.
${PROVES}
${WHERE}

3. Write \`${file}\`:
{"capability": "${c.capability}", "chunk": ${c.chunk}, "model": "${model}", "rows": [
  {"scenario_id": "<id exactly as listed>", "verdict": "linked|partial|none|contradicts",
   "tests": [{"file": "<repo-relative path>", "test_name": "<exactly as declared>", "line": <line of the declaration>}],
   "reason": "<one or two sentences: which assertion proves it, or what you searched for and did not find>",
   "unproven": "<partial only: the part of the scenario no test asserts>"}
]}
- Exactly one row per scenario in the chunk, no others.
- \`test_name\`: the Rust \`fn\` name, the Python \`def\` name, or the title string of the vitest \`it(...)\` / \`test(...)\`. For a shell test script with no per-case function use \`""\` (file-level).
- \`tests\` is \`[]\` for \`none\`, and non-empty for every other verdict (for \`contradicts\`, the contradicting test).
4. Validate: \`${validateCmd(c, 'link', file)}\`.
${RAILS}

Return the file path, whether the validator passed, and the count of each verdict.`

const auditPrompt = (c, links, file) => `You are auditing links between OpenSpec scenarios and tests for capability \`${c.capability}\`, chunk ${c.chunk}. Another agent claimed each \`linked\` scenario is proven by the named test(s). A wrong link makes an unproven requirement look proven, so be sceptical: default to rejecting when the test does not clearly assert the scenario's outcome.

1. Read \`${links}\` and the scenario texts (\`${listCmd(c)}\`).
2. Audit EVERY \`linked\` row (the pilot found about 1 in 4 sampled links had a THEN/AND clause no test asserts, so nothing is left unaudited).
3. For each row, open the named test(s) and read the assertions. Check each THEN and AND clause of the scenario against an assertion; one unasserted clause makes it \`partial\`.
${PROVES}
   Confirm only a true \`linked\`. Otherwise set \`confirmed: false\` and give the verdict it should have had.
4. Write \`${file}\`:
{"capability": "${c.capability}", "chunk": ${c.chunk}, "rows": [
  {"scenario_id": "...", "confirmed": true|false, "revised_verdict": "partial|none|contradicts (only when not confirmed)",
   "reason": "<the assertion that proves it, or exactly why it does not>", "unproven": "<when revised to partial>"}
]}
   If there are no \`linked\` rows at all, write the file with \`"rows": []\`.
5. Validate: \`${validateCmd(c, 'audit', file, `--links ${links}`)}\`.
${RAILS}

Return: the file path, whether the validator passed, \`linked\` (how many rows in the links file are \`linked\`), \`nonLinked\` (how many are not), \`audited\` (rows you judged) and \`rejected\` (rows with confirmed false).`

const classifyPrompt = (c, links, audit, file) => `You are classifying OpenSpec scenarios that have no proving test, for capability \`${c.capability}\`, chunk ${c.chunk}. The question for each: does the SHIPPED CODE do what the scenario says?

Your input set is every row in \`${links}\` whose verdict is not \`linked\`, plus every row in \`${audit}\` with \`"confirmed": false\` (if that file exists). Scenario texts: \`${listCmd(c)}\`.

For each, read the production code (not just the tests) and choose one class:
- \`test-gap\`: the code does what the scenario says; only the test is missing or partial. Cite the code that implements it, and name the test file to extend or the obvious home for a new test in \`test_surface\`.
- \`out-trade\`: the code does something different from the scenario, or does not do it at all. ONE clause the code contradicts (a different value, field name, endpoint, order, or a step the code does not take) makes the whole row an out-trade, even when every other clause is implemented and tested; say which clause. State \`spec_says\` and \`code_does\` in one sentence each, concretely (values, order, wording), and cite the code.
- \`in-flight\`: an open change under \`openspec/changes/<name>/\` (not \`archive/\`) will itself remove the difference: either its delta under \`openspec/changes/<name>/specs/${c.capability}/\` rewrites THIS scenario to match the code, or its unticked tasks are the code that will make the scenario true. Name the change directory in \`change\`. Check with \`ls openspec/changes\` and by reading the deltas. An open change that merely explains why the code behaves as it does, through a delta on a DIFFERENT capability or scenario, does not make this in-flight: archiving it would leave this scenario still wrong. That case is an \`out-trade\`; cite the change in \`reason\`.
- \`offline-unverifiable\`: the behaviour is hardware, prod-only, by-ear or deployment-time and cannot be confirmed by reading the repo (say which verify-pi / verify-vm check or manual step covers it, if one does).
Be honest about the limit of code reading: if you cannot find the code that would implement the scenario after a real search, that is \`out-trade\` with \`code_does: "no implementation found; searched <what>"\`, not \`test-gap\`.

Grade each row \`major\` or \`minor\` by the EFFECT of the difference, not by which capability it is in. For a test-gap, grade the UNPROVEN PART only: \`major\` when the thing no test asserts is itself what someone would hear or whether the command works; \`minor\` when that audible outcome is asserted by some test and only a detail is not (the exact request body, a log line or span, a field in the envelope, or the same behaviour composed through a higher layer). Run 1 graded 88 gaps major and only 13 were scenarios with no test at all, so be strict:
- \`major\`: it changes what someone in the house hears or whether a spoken command works, or it would leave the box dead with no automatic recovery. Examples: the wrong thing plays, a timer does not fire, a command is refused or misrouted, a spoken answer is missing or wrong, wake stops working, a service stays down.
- \`minor\`: everything else. Log and span field names, exact spoken wording, timing budgets, dev-VM and test-harness behaviour, packaging details, internal tooling.

Write \`${file}\`:
{"capability": "${c.capability}", "chunk": ${c.chunk}, "rows": [
  {"scenario_id": "...", "class": "test-gap|out-trade|in-flight|offline-unverifiable", "grade": "major|minor",
   "code": [{"file": "<repo-relative>", "line": <n>}], "reason": "...",
   "spec_says": "...", "code_does": "...", "change": "<openspec/changes dir name>", "test_surface": "...", "unproven": "..."}
]}
Only include the optional keys that apply to the class. If the input set is empty, write \`"rows": []\`.
Validate: \`${validateCmd(c, 'classify', file, `--links ${links} --audit ${audit}`)}\` (drop \`--audit ...\` if that file does not exist).
${RAILS}

Return the file path, whether the validator passed, and the counts: testGaps, outTrades, inFlight, offline, majorOutTrades, majorTestGaps.`

const EVIDENCE = `
EVIDENCE RULES (from .scratch/spec-traceability/01-out-trade-adjudication.md, Step 3):
- \`defect\` (spec right, code wrong) needs a concrete code path showing the scenario does not hold, AND a reason to believe the spec is the intended behaviour. "No test found" is not evidence of a defect.
- \`spec-wrong\` (code right, spec stale or never true) needs a positive reason the code's behaviour is the intended one: a later recorded decision, a deliberate commit, a newer archived change, or a scenario that was never implementable as written. These verdicts are acted on WITHOUT the owner reviewing them, so hold this bar strictly.
- If neither can be shown, the verdict is \`unsure\`. Do not guess, and do not pick the side that is easier to fix.
Where to look:
- History, read-only git: which side moved last and why. \`git log --follow -- openspec/specs/<capability>/spec.md\`, \`git log -S'<distinctive text>'\`, \`git blame\`, and the same on the code. Read the commit messages.
- Intent: the archived change that introduced or last modified the scenario (\`openspec/changes/archive/\`, grep for the scenario name), \`design/DESIGN.md\`, and \`.scratch/\` issues with recorded decisions.
- Known archive damage: \`openspec archive\` replaces a MODIFIED requirement wholesale, so a stale delta can silently delete newer spec prose. A spec that reads OLDER than the change that last touched the code points to \`spec-wrong\` with evidence kind \`archive-damage\`.
- If only the behaviour of the live system would settle it, the verdict is \`unsure\` and the question says "needs a prod check".`

const adjudicatePrompt = (c, classify, file) => `You are adjudicating out-trades for capability \`${c.capability}\`, chunk ${c.chunk}: scenarios where the OpenSpec spec says one thing and the shipped code does another. For each, decide which side is wrong.

Input: every row with \`"class": "out-trade"\` in \`${classify}\`. Scenario texts: \`${listCmd(c)}\`. First re-check the classifier: read the cited code yourself. If the code in fact does what the scenario says, the verdict is still required, so use \`unsure\` with a question that starts "Not an out-trade:" and explains.
${EVIDENCE}

Write \`${file}\`:
{"capability": "${c.capability}", "chunk": ${c.chunk}, "rows": [
  {"scenario_id": "...", "verdict": "defect|spec-wrong|unsure", "grade": "major|minor",
   "evidence": [{"kind": "history|intent|code|prod|archive-damage", "ref": "<commit hash, file:line, or change directory>", "note": "<what it shows>"}],
   "reasoning": "<how the evidence leads to the verdict, in a few sentences>",
   "defect_summary": "<defect only: what is broken, where, and what a user would notice>",
   "proposed_spec_text": "<spec-wrong only: the corrected scenario, complete, starting with its '#### Scenario:' heading. Keep the scenario NAME unchanged unless the name itself is false>",
   "question": "<unsure only: the two readings, the evidence for each, which way you lean, and what each answer would trigger; answerable in one line>"}
]}
Keep the classifier's \`grade\` unless you have a reason to change it (say why in \`reasoning\`).
Validate: \`${validateCmd(c, 'verdicts', file, `--classify ${classify}`)}\`.
${RAILS}

Return: the file path, whether the validator passed, counts of defects / specWrong / unsure, \`toRefute\` (the scenario IDs of every \`major\` row whose verdict is defect or spec-wrong, plus every \`spec-wrong\` row of any grade), and \`majors\` (one object per major row: scenario_id, verdict, and a one-line summary).`

const refutePrompt = (c, classify, verdicts, ids) => `You are the opposing counsel for adjudicated out-trades in capability \`${c.capability}\`, chunk ${c.chunk}. Another agent decided, for each scenario below, whether the SPEC is wrong or the CODE is wrong. Your job is to build the best honest case for the OPPOSITE verdict, from the repository's own evidence, and then say whether that case actually holds.

Scenarios to challenge: ${ids.map(i => '`' + i + '`').join(', ')}
Read their rows in \`${verdicts}\` and \`${classify}\`, the scenario texts (\`${listCmd(c)}\`), and then do your own digging; do not just re-read the evidence you were given.
${EVIDENCE}

For each scenario add a \`refutation\` object to its row in \`${verdicts}\` (edit that file in place; change nothing else in it, and do not change any verdict):
"refutation": {"stance": "agrees|disagrees", "confident": true|false, "argument": "<the opposing case and the evidence for it (commit, file:line, change dir); or, if you agree, the strongest objection you tried and why it fails>"}
\`disagrees\` + \`confident: true\` only when you found evidence the original verdict did not weigh and that would change it. An argument from plausibility alone is \`confident: false\`.
Validate afterwards: \`${validateCmd(c, 'verdicts', verdicts, `--classify ${classify}`)}\`.
${RAILS}
(For this task your one output file is \`${verdicts}\`.)

Return the file path, whether the validator passed, how many rows you refuted, and \`disagreements\` (scenario IDs where you disagree confidently).`

// ---------------------------------------------------------------------------
// One chunk, end to end. No barriers: each chunk runs its own chain.
// ---------------------------------------------------------------------------
async function link(c, model, file, label) {
  return agent(linkPrompt(c, model, file), { schema: LINK_RET, phase: 'Link', label: `${label}:${tag(c)}`, model, effort: model === 'haiku' ? 'low' : 'medium' })
}

async function runChunk(c) {
  const dir = dirOf(c)
  const out = { capability: c.capability, chunk: c.chunk, scenarios: countOf(c), dir, escalated: false, failed: null }
  const links = `${dir}/links.json`

  if (COMPARE) {
    const [h, s] = await parallel([
      () => link(c, 'haiku', `${dir}/links.haiku.json`, 'link-haiku'),
      () => link(c, 'sonnet', `${dir}/links.sonnet.json`, 'link-sonnet'),
    ])
    out.compare = { haiku: h, sonnet: s }
    if (!h || !s) out.failed = 'link'
    return out
  }

  let linkModel = LINK_MODEL
  if (!SKIP_LINK) {
    out.link = await link(c, linkModel, links, `link-${linkModel}`)
    if (!out.link || !out.link.valid) { out.failed = 'link'; return out }
  }

  const audit = `${dir}/audit.json`
  const auditOnce = n => agent(auditPrompt(c, links, audit), { schema: AUDIT_RET, phase: 'Audit', label: `audit${n}:${tag(c)}`, model: 'sonnet', effort: 'medium' })
  out.audit = await auditOnce('')
  if (!out.audit || !out.audit.valid) { out.failed = 'audit'; return out }

  const tooManyRejected = a => a.audited > 0 && a.rejected / a.audited > 0.2
  if (tooManyRejected(out.audit)) {
    if (linkModel !== 'sonnet') {
      // Keep the first attempt's numbers in the summary; the re-link overwrites links.json and audit.json.
      out.firstPass = { model: linkModel, link: out.link || null, audit: out.audit }
      out.escalated = true
      linkModel = 'sonnet'
      log(`${tag(c)}: audit rejected ${out.audit.rejected}/${out.audit.audited} ${out.firstPass.model} links; re-linking on sonnet`)
      out.link = await link(c, 'sonnet', links, 'relink-sonnet')
      if (!out.link || !out.link.valid) { out.failed = 'relink'; return out }
      out.audit = await auditOnce('-2')
      if (!out.audit || !out.audit.valid) { out.failed = 'audit-2'; return out }
    }
    // Every linked row is audited, so a high rejection rate on Sonnet links needs no
    // further action: rejected rows are re-classed and only confirmed rows are applied.
    if (tooManyRejected(out.audit)) out.highRejection = true
  }
  out.linkModel = linkModel

  if (out.audit.nonLinked + out.audit.rejected === 0) return out

  const classify = `${dir}/classify.json`
  out.classify = await agent(classifyPrompt(c, links, audit, classify), { schema: CLASSIFY_RET, phase: 'Classify', label: `classify:${tag(c)}`, model: 'sonnet', effort: 'medium' })
  if (!out.classify || !out.classify.valid) { out.failed = 'classify'; return out }
  if (out.classify.outTrades === 0) return out

  const verdicts = `${dir}/verdicts.json`
  out.verdicts = await agent(adjudicatePrompt(c, classify, verdicts), { schema: VERDICT_RET, phase: 'Adjudicate', label: `adjudicate:${tag(c)}`, model: 'opus', effort: 'high' })
  if (!out.verdicts || !out.verdicts.valid) { out.failed = 'adjudicate'; return out }
  if (!out.verdicts.toRefute.length) return out

  out.refute = await agent(refutePrompt(c, classify, verdicts, out.verdicts.toRefute), { schema: REFUTE_RET, phase: 'Refute', label: `refute:${tag(c)}`, model: 'opus', effort: 'medium' })
  if (!out.refute || !out.refute.valid) out.failed = 'refute'
  return out
}

// ---------------------------------------------------------------------------
// Main
// ---------------------------------------------------------------------------
if (!CHUNKS.length) return { error: 'no chunks passed: run `python3 scripts/spec_trace.py chunks` and pass its output as args.chunks' }
const bad = CHUNKS.filter(c => !c || !c.capability || !c.chunk || !countOf(c))
if (bad.length) return { error: `${bad.length} malformed chunk(s); each needs capability, chunk, and scenario_ids or count` }

log(`spec-trace run "${RUN}" (${TODAY}): ${CHUNKS.length} chunk(s), ${CHUNKS.reduce((n, c) => n + countOf(c), 0)} scenarios, ${COMPARE ? 'COMPARE haiku vs sonnet (link only)' : `link model ${LINK_MODEL}${SKIP_LINK ? ' (link skipped, using existing links.json)' : ''}`}`)

const settled = await parallel(CHUNKS.map(c => () => runChunk(c)))
const results = settled.map((r, i) => r || { capability: CHUNKS[i].capability, chunk: CHUNKS[i].chunk, dir: dirOf(CHUNKS[i]), failed: 'crashed' })

const failed = results.filter(r => r.failed)
for (const r of failed) log(`FAILED ${r.capability}#${r.chunk} at stage "${r.failed}": no usable output past that stage; re-run this chunk`)

const sum = f => results.reduce((n, r) => n + (f(r) || 0), 0)
const totals = COMPARE ? null : {
  linked: sum(r => r.audit && r.audit.linked),
  nonLinked: sum(r => r.audit && r.audit.nonLinked),
  audited: sum(r => r.audit && r.audit.audited),
  auditRejected: sum(r => r.audit && r.audit.rejected),
  testGaps: sum(r => r.classify && r.classify.testGaps),
  outTrades: sum(r => r.classify && r.classify.outTrades),
  inFlight: sum(r => r.classify && r.classify.inFlight),
  offline: sum(r => r.classify && r.classify.offline),
  defects: sum(r => r.verdicts && r.verdicts.defects),
  specWrong: sum(r => r.verdicts && r.verdicts.specWrong),
  unsure: sum(r => r.verdicts && r.verdicts.unsure),
  confidentDisagreements: sum(r => r.refute && r.refute.disagreements.length),
  escalatedChunks: results.filter(r => r.escalated).length,
  highRejectionChunks: results.filter(r => r.highRejection).length,
}

return {
  run: RUN, today: TODAY, runDir: RUN_DIR, mode: COMPARE ? 'compare' : 'full', linkModel: COMPARE ? null : LINK_MODEL,
  chunks: results.length, failed: failed.map(r => ({ capability: r.capability, chunk: r.chunk, stage: r.failed })),
  totals,
  majors: results.flatMap(r => (r.verdicts && r.verdicts.majors) || []),
  results,
}
