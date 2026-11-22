export const meta = {
  name: 'scratch-loop',
  description: 'Work the ready-for-agent .scratch queue: pick, package, implement, verify (gate + two-lens critic + refutation + mutation), land, repeat',
  whenToUse: 'Run with Workflow({name:"scratch-loop", args:{today:"YYYY-MM-DD", scope?:"<.scratch subdir>", only?:["<issue file>", ...], onlyNote?:"<unit-order notes>", max?:N, finalGate?:bool, testGap?:bool, coAuthor?:"Claude <model> <noreply@anthropic.com>"}})',
  phases: [
    { title: 'Queue', detail: 'clean-tree check, scan .scratch for ready-for-agent, re-verify loop-ability, order' },
    { title: 'Package', detail: 'spec text, sibling couplings, test surface — in parallel' },
    { title: 'Implement', detail: 'opus-implementer, TDD, no commit' },
    { title: 'Measure', detail: 'report-only items: one measurer; a second + reconciler only when it produced numbers' },
    { title: 'Verify', detail: 'gate + two adversarial-critic lenses (read-only), dedupe, refute blockers/majors, then mutation test alone' },
    { title: 'Fix', detail: 'one retry with a sharper spec; re-verify = gate + resolution check of the round-1 findings + mutation' },
    { title: 'Land', detail: 'jj commit on main, issue file updated' },
    { title: 'Final gate', detail: 'preflight + deploy-vm + make test-all once the queue is empty' },
  ],
}

// ---------------------------------------------------------------------------
// Args
// ---------------------------------------------------------------------------
const TODAY = (args && args.today) || 'UNKNOWN-DATE'   // Date is unavailable in scripts
const SCOPE = (args && args.scope) ? `.scratch/${args.scope}` : '.scratch'
const MAX = (args && args.max) || 99
// Selected grouping: an ordered list of issue files (repo-relative). When set, only these are worked, in this order.
const ONLY = (args && Array.isArray(args.only) && args.only.length) ? args.only : null
const ONLY_NOTE = (args && args.onlyNote) || ''
// Test-gap units add tests for behaviour that already exists: the diff is tests only, so the
// mutation stage mutates the production code each test claims to prove, and one critic lens
// checks the tagged scenario clause by clause (.scratch/spec-traceability/TEST-GAPS.md).
const TEST_GAP = !!(args && args.testGap)
const inOnly = f => !ONLY || ONLY.some(o => f === o || f.endsWith(o) || o.endsWith(f))
const FINAL_GATE = !(args && args.finalGate === false)
// The model is not visible to the script; pass coAuthor when the session runs on a different one.
const CO_AUTHOR = (args && args.coAuthor) || 'Claude Opus 5.5 (1M context) <noreply@anthropic.com>'
const CO_AUTHOR_LINE = `Co-Authored-By: ${CO_AUTHOR}`
const CWD = '/Users/mazhewitt/projects/radiobox'
// Every agent() pins a model and effort so a run does not depend on the session model:
// Opus for judgement (queue, implementer, critics, refuters, reconciler), Sonnet for
// run-and-report stages (package, gate, mutation, land, final gate), Haiku for the dedupe.

const RAILS = `
SAFETY RAILS (non-negotiable): never run make deploy-pi / update-pi / deploy-macstudio / pair-* or any ansible playbook directly, and never deploy to the Pi, Mac Studio or NAS; \`make deploy-vm\` (the laptop's Fusion dev VM) is allowed ONLY when this prompt explicitly asks for it. Never edit files under openspec/specs/ directly (spec deltas go in openspec/changes/<name>/); never push, never force-push, never rewrite history; never touch the Pi or NAS except read-only queries where the task explicitly says so. Never pipe a gate command (make test-local | tail) — redirect to a file, check $?, then read the tail. Working directory: ${CWD}. Finish the task within your turn — never end your turn waiting for a background task notification; poll the output file in-turn instead.`

// Critics, refuters and the resolution checker run while the gate is using the tree.
const READ_ONLY = `
READ-ONLY: another agent is running the test gate on this working tree right now. Do not edit, mutate, stash or restore any file in ${CWD}, and do not run tests or builds there (concurrent test runs collide and red timing-based tests). If you must execute something to prove a point, copy what you need into a scratch directory outside the repo and run it there.`

// Critics kept flagging the workflow's own staging as defects (e.g. "issue Status not updated").
const STAGING = `
How this workflow is staged (none of these is a finding): the implementer does not commit and does not touch the .scratch issue file — the landing stage updates the issue Status/Comments and .scratch/README.md and makes the commit after verification. make test-local is run by a separate gate stage and the new tests are mutation-tested by a separate stage. The issue's recorded decision is the spec for this change; openspec/specs/ requirements bind too. Out-of-scope work the decision did not ask for is not a finding.`

// ---------------------------------------------------------------------------
// Schemas
// ---------------------------------------------------------------------------
const QUEUE = {
  type: 'object',
  properties: {
    treeClean: { type: 'boolean' },
    treeStatus: { type: 'string' },
    items: {
      type: 'array',
      items: {
        type: 'object',
        properties: {
          file: { type: 'string' },
          title: { type: 'string' },
          kind: { type: 'string', enum: ['code', 'measure'] },
          loopable: { type: 'boolean' },
          skipReason: { type: 'string' },
          decision: { type: 'string' },
          sizeRank: { type: 'integer' },
          readmeOrder: { type: 'integer' },
        },
        required: ['file', 'title', 'kind', 'loopable', 'decision', 'sizeRank'],
      },
    },
  },
  required: ['treeClean', 'items'],
}

const TEXT = { type: 'object', properties: { text: { type: 'string' } }, required: ['text'] }

const IMPL = {
  type: 'object',
  properties: {
    status: { type: 'string', enum: ['done', 'blocked', 'pushback'] },
    summary: { type: 'string' },
    filesChanged: { type: 'array', items: { type: 'string' } },
    testsAdded: { type: 'array', items: { type: 'string' } },
    testCommand: { type: 'string' },
    gateLog: { type: 'string' },
    pushback: { type: 'string' },
    rebuttals: { type: 'string' },
  },
  required: ['status', 'summary', 'filesChanged', 'testsAdded', 'testCommand'],
}

const GATE = {
  type: 'object',
  properties: {
    green: { type: 'boolean' },
    exitCode: { type: 'integer' },
    cause: { type: 'string', enum: ['none', 'code', 'environment'] },
    diagnosis: { type: 'string' },
    tail: { type: 'string' },
    logPath: { type: 'string' },
  },
  required: ['green', 'exitCode', 'cause', 'tail'],
}

const MUTATION = {
  type: 'object',
  properties: {
    allTestsObserveDefect: { type: 'boolean' },
    results: {
      type: 'array',
      items: {
        type: 'object',
        properties: { test: { type: 'string' }, mutation: { type: 'string' }, wentRed: { type: 'boolean' }, restoredGreen: { type: 'boolean' }, guard: { type: 'boolean' } },
        required: ['test', 'mutation', 'wentRed', 'restoredGreen'],
      },
    },
    treeRestoredByteIdentical: { type: 'boolean' },
  },
  required: ['allTestsObserveDefect', 'results', 'treeRestoredByteIdentical'],
}

const FINDING = {
  type: 'object',
  properties: {
    title: { type: 'string' },
    file: { type: 'string' },
    severity: { type: 'string', enum: ['blocker', 'major', 'minor'] },
    evidence: { type: 'string' },
    fix: { type: 'string' },
  },
  required: ['title', 'severity', 'evidence'],
}
const FINDINGS = { type: 'object', properties: { findings: { type: 'array', items: FINDING } }, required: ['findings'] }

const VERDICT = {
  type: 'object',
  properties: {
    refuted: { type: 'boolean' },
    confident: { type: 'boolean' },
    reason: { type: 'string' },
  },
  required: ['refuted', 'confident', 'reason'],
}

const RESOLUTION = {
  type: 'object',
  properties: {
    items: {
      type: 'array',
      items: {
        type: 'object',
        properties: {
          id: { type: 'integer' },
          outcome: { type: 'string', enum: ['fixed', 'rebutted', 'open'] },
          evidence: { type: 'string' },
        },
        required: ['id', 'outcome', 'evidence'],
      },
    },
  },
  required: ['items'],
}

const MEASURE = {
  type: 'object',
  properties: {
    ok: { type: 'boolean' },
    method: { type: 'string' },
    table: { type: 'string' },
    caveats: { type: 'string' },
    blocked: { type: 'string' },
  },
  required: ['ok', 'method', 'table'],
}

const RECONCILE = {
  type: 'object',
  properties: { agree: { type: 'boolean' }, report: { type: 'string' }, discrepancies: { type: 'string' } },
  required: ['agree', 'report'],
}

const LAND = {
  type: 'object',
  properties: { commit: { type: 'string' }, issueStatus: { type: 'string' } },
  required: ['commit', 'issueStatus'],
}

// ---------------------------------------------------------------------------
// Phase 1 — Queue
// ---------------------------------------------------------------------------
phase('Queue')
const queue = await agent(`First run \`jj diff --stat\` in ${CWD}: set treeClean=true only if it reports no changes, and put its output in treeStatus. Then scan ${SCOPE} (recursively, *.md, excluding .scratch/archive) for files whose Status line contains "ready-for-agent". For EACH candidate read the whole file and re-verify the four loop-ability criteria from the scratch-loop skill (.claude/skills/scratch-loop/SKILL.md, section 1): offline-verifiable, no open design decision, clear test surface, no cross-service HTTP contract change; also skip if a stated dependency is unshipped or input data does not exist. The label is a hint, not a guarantee.

Classify kind: "code" = a code change verified by make test-local; "measure" = a report-only task (a Loki query, a corpus sweep, a measurement written back into the issue with no product code). A "measure" item is loop-able even if it needs the Pi or NAS read-only — the human decided so; record the exact access it needs in skipReason-style prose in \`decision\`.

${ONLY ? `SELECTED GROUPING — consider ONLY these issue files, in this order, and ignore every other ready-for-agent file (do not list the others, not even as skipped):\n${ONLY.map((f, i) => `${i + 1}. ${f}`).join('\n')}\nWhere an issue's "Refined" section splits the work into serial units, emit ONE item per unit (same \`file\`; title "<issue short name> — unit N: <what>"; \`decision\` = the Status line + that unit's scope quoted verbatim + one line naming the sibling units that are NOT part of this item). A single-unit issue is one item. Set readmeOrder = 10 × (the file's 1-based position in the list above) + the unit's run position (0 for a single-unit issue); this overrides any README staging. ${ONLY_NOTE}\n\n` : ''}Quote the recorded decision verbatim in \`decision\` (Status line + the dated decision comment). If ${SCOPE}/README.md stages the items, fill readmeOrder from it (README order wins over size). sizeRank: 1 = smallest.
${RAILS}`, { schema: QUEUE, model: 'opus', effort: 'medium' })

if (!queue.treeClean) {
  log(`Working copy is not clean — refusing to start (escalation reverts and landing commits the whole tree):\n${queue.treeStatus || ''}`)
  return { today: TODAY, scope: SCOPE, stopped: 'working copy not clean at start', treeStatus: queue.treeStatus }
}

const ordered = queue.items
  .filter(i => i.loopable && inOnly(i.file))
  .sort((a, b) => (a.readmeOrder ?? 99) - (b.readmeOrder ?? 99) || a.sizeRank - b.sizeRank)
  .slice(0, MAX)
const skipped = queue.items.filter(i => !i.loopable && inOnly(i.file))
log(`Queue: ${ordered.length} loop-able, ${skipped.length} skipped (${skipped.map(s => s.file + ': ' + (s.skipReason || '?')).join('; ') || 'none'})`)

// ---------------------------------------------------------------------------
// Helpers (each is one iteration's stage; iterations run STRICTLY serially
// because every one lands a commit on main in the same working copy)

// ---------------------------------------------------------------------------
// Helpers (each is one iteration's stage; iterations run STRICTLY serially
// because every one lands a commit on main in the same working copy)
// ---------------------------------------------------------------------------
async function assemblePackage(item) {
  // barrier is correct here: the implementer prompt needs all three pieces
  const [spec, siblings, surface] = await parallel([
    () => agent(`Dispatch package, part SPEC. Issue: ${item.file}. Recorded decision: ${item.decision}
Grep openspec/specs/ for every capability this change touches and return the relevant requirement/scenario text VERBATIM with spec paths, or state explicitly that no spec covers it. Say whether the change will alter spec'd behaviour (then a delta under openspec/changes/<name>/ is part of the iteration). Return only the package text.${RAILS}`,
      { schema: TEXT, phase: 'Package', label: `spec:${item.title}`, model: 'sonnet', effort: 'low' }),
    () => agent(`Dispatch package, part SIBLINGS. Issue: ${item.file}. Read every sibling .md in the same .scratch directory (and its README if any) and quote any recorded decisions, couplings or "ship together" notes that constrain this change. Also quote the relevant CONTEXT.md / design/DESIGN.md terms if they name the mechanism. Return only the package text.${RAILS}`,
      { schema: TEXT, phase: 'Package', label: `siblings:${item.title}`, model: 'sonnet', effort: 'low' }),
    () => agent(`Dispatch package, part TEST SURFACE. Issue: ${item.file}. Recorded decision: ${item.decision}
Locate the code the change lands in and the existing test file(s) that exercise that boundary (Rust: crates/**/tests or #[cfg(test)]; resolver: resolver/tests/unit or tests/contract; satellite: satellite/tests). Name the exact test command for that surface (e.g. cargo test -p radiobox-orchestrator --lib <mod>, cd resolver && npx vitest run <file>, cd satellite && pytest <file>). Note any test-double that could NOT observe the defect (by-reference sinks, over-mocked HTTP). If the issue touches the resolver↔orchestrator contract, say so — that disqualifies it. Return only the package text.${RAILS}`,
      { schema: TEXT, phase: 'Package', label: `surface:${item.title}`, model: 'sonnet', effort: 'medium' }),
  ])
  return { spec: spec?.text || '(spec agent failed)', siblings: siblings?.text || '(sibling agent failed)', surface: surface?.text || '(surface agent failed)' }
}

function implPrompt(item, pkg, retryNote) {
  return `Implement ONE .scratch issue with TDD (failing test first, then make it pass, then refactor).
Issue file: ${item.file}
Recorded decision (do exactly this, nothing wider): ${item.decision}

=== SPEC CONTEXT ===
${pkg.spec}
=== SIBLING COUPLINGS ===
${pkg.siblings}
=== TEST SURFACE ===
${pkg.surface}
${retryNote ? `=== RETRY — previous attempt failed. For EACH item below either fix it, or rebut it with file:line evidence in \`rebuttals\` (a wrong finding is worth rebutting; do not fix what is not broken) ===\n${retryNote}\n` : ''}
Rules: the spec above can be wrong — if the decision contradicts the code or the spec, STOP and return status "pushback" with the contradiction; that is a finding, not disobedience. Do NOT commit and do NOT edit the .scratch issue file — the landing stage does both. Run the focused test command, then \`make test-local > /tmp/scratch-loop-gate.log 2>&1; echo EXIT=$?\` and put the log path in gateLog. If the resolver response shape changes, regenerate contracts per CLAUDE.md. Keep the default/unchanged path byte-identical.${RAILS}`
}

// ---------------------------------------------------------------------------
// Verify
// ---------------------------------------------------------------------------
function gatePrompt(envNote) {
  return `${envNote ? `A previous gate run on this tree went red for what looked like an ENVIRONMENT reason:\n${envNote}\nIf that cause is repo-local and reversible (e.g. satellite/.venv on the wrong Python — recreate it with \`uv venv --python 3.13\` and reinstall; a stale build dir), fix it first. Never change system settings. Then ` : ''}Run the gate: \`cd ${CWD} && make test-local > /tmp/scratch-loop-verify.log 2>&1; echo EXIT=$?\` (do not pipe). Report exitCode, green, and the last 40 lines. NB per memory: from a secondary jj workspace the LAST leg (size-gate self-test) can be a false red; read per-leg results.
Classify a red run in \`cause\`: "code" if any failure could plausibly come from the uncommitted diff (\`jj diff --stat\`) — a compile error, an assertion failure in or near changed code, a test the diff added. "environment" ONLY with positive evidence of an environmental cause AND no failure touching changed code: a test binary SIGKILLed on exec (macOS fresh-exec stall), subprocess.TimeoutExpired in the known-flaky deploy/_lib whatsapp-pair / driftwatch tests, a venv on the wrong Python, a port already in use, another gate running concurrently. If unsure, "code". Green → "none". Put the evidence in \`diagnosis\`.${RAILS}`
}

// Returns the gate result; an environment red gets exactly one re-run (which may repair a repo-local env).
async function runGate(item, tag) {
  let gate = await agent(gatePrompt(null), { schema: GATE, phase: 'Verify', label: `gate${tag}:${item.title}`, model: 'sonnet', effort: 'low' })
  if (gate && !gate.green && gate.cause === 'environment') {
    log(`Gate red for an environment reason on ${item.title} — re-running once: ${gate.diagnosis || ''}`)
    gate = await agent(gatePrompt(gate.diagnosis || gate.tail), { schema: GATE, phase: 'Verify', label: `gate-rerun${tag}:${item.title}`, model: 'sonnet', effort: 'medium' })
  }
  return gate
}

function mutationPrompt(impl) {
  if (TEST_GAP) return `Mutation-test the NEW tests. Diff: \`jj diff\` in ${CWD}. You are the only agent using the tree right now. Tests claimed: ${JSON.stringify(impl.testsAdded)}. This unit adds tests for behaviour that already exists, so the diff is tests only and there is no changed production line to mutate. For each new or extended test: find the production branch that implements the scenario clause the test asserts, delete or invert it, run the focused command (${impl.testCommand}), confirm RED, restore the file BYTE-IDENTICALLY (copy the original aside first, cmp after), confirm GREEN. One mutation per distinct clause a test claims. A test that stays green when the code it claims to prove is broken is inert: report it with wentRed=false. Never set guard=true in this mode. Leave the tree exactly as you found it; verify with jj diff --stat before and after being identical.${RAILS}`
  return `Mutation-test the NEW tests only. Diff: \`jj diff\` in ${CWD}. You are the only agent using the tree right now. Tests claimed: ${JSON.stringify(impl.testsAdded)}. For each new test: delete or invert the branch it claims to cover — the mutated line must be one the diff added or changed — run its focused command (${impl.testCommand}), confirm RED, restore the file BYTE-IDENTICALLY (copy the original aside first, cmp after), confirm GREEN. Report every test that stayed green under mutation — that test is inert. A test that only goes red when you mutate code OUTSIDE the diff is a guard on existing behaviour, not coverage of this change: report it with guard=true and the outside file in \`mutation\`. Guards are reported, not failed: they leave allTestsObserveDefect true. Leave the tree exactly as you found it; verify with jj diff --stat before and after being identical.${RAILS}`
}

// Two lenses instead of five: the 2026-09-22 run showed deploy-rollback never produced a surviving
// finding on its own and the same defect was reported by three lenses at once.
const LENSES = [
  ['spec-and-tests', `(1) does any openspec/specs/ requirement now contradict the change, or does it alter spec'd behaviour without a delta under openspec/changes/? (2) would each new test still pass with the change reverted — name the exact double or fixture that cannot see the defect; reason from the code, do not run it; (3) is the default/unchanged path byte-identical, or has scope silently widened?`],
  ['couplings-and-deploy', `(1) read the sibling .scratch files in the same directory (and any archived issue they cite) and check the change does not break a recorded decision or accepted mitigation there; (2) deploy/rollback/partial-run paths: an old binary reading new state, a partial Ansible run, enable-before-image-rebuild, a container restart mid-change.`],
]

const TEST_GAP_LENSES = [
  ['scenario-coverage', `this is a test-gap unit: it adds tests for behaviour the code already has, and links them to scenarios with \`spec: <capability>/<scenario-slug>\` tags and rows in traceability/ledger.tsv. (1) For each tag or ledger row the diff adds, read that scenario in openspec/specs/<capability>/spec.md and check the tagged test sets up every WHEN condition and asserts EVERY THEN/AND clause; name each clause that is not asserted (major: the link claims more than the test proves). (2) Would the test still pass if the production behaviour were absent — name the exact double or fixture that cannot see it; reason from the code, do not run it. (3) Is a test bent to pass: does it assert what the code does where the scenario says something else? That is a blocker; the scenario is an out-trade and the unit must be escalated, not landed. (4) Did the diff change production behaviour? Anything beyond a visibility or test-seam change is major.`],
]
const ACTIVE_LENSES = () => (TEST_GAP ? TEST_GAP_LENSES : LENSES)

function criticPrompt(item, name, q) {
  return `Review the uncommitted change in ${CWD} (\`jj diff\`; the change is the diff against @-). Lens "${name}": ${q}
Issue: ${item.file}. Recorded decision (this is the spec for the change): ${item.decision}
${CWD}/CODING_STANDARDS.md also binds the diff: cite the rule heading; a Hard rule breach is major, a Judgement rule breach is minor; skip anything it lists as mechanically enforced.
Return only evidence-backed findings (file:line + what breaks). Severity: blocker = must not land; major = fix before landing; minor = note. Floor: contradicting an openspec/specs/ requirement, the recorded decision, or a sibling issue's recorded decision is at least major. Empty findings is a valid answer.${STAGING}${READ_ONLY}${RAILS}`
}

// One refuter per finding; a second only when the first is not confident (or failed).
// A finding survives unless a confident refuter — or both refuters — refute it. A failed refuter never refutes.
async function refute(f) {
  const ask = k => agent(`Try to REFUTE this critic finding against the actual diff in ${CWD} (refuter ${k}, work independently): "${f.title}" — ${f.evidence}. Default to refuted=true if you cannot reproduce the concern from the code. Set confident=false if the evidence is ambiguous or you could not check the decisive point.${STAGING}${READ_ONLY}${RAILS}`,
    { schema: VERDICT, phase: 'Verify', label: `refute${k}:${f.title.slice(0, 40)}`, model: 'opus', effort: 'medium' })
  const v1 = await ask(1)
  if (v1 && v1.confident) return { f, survives: !v1.refuted }
  const v2 = await ask(2)
  const vs = [v1, v2]
  return { f, survives: vs.some(v => !v || !v.refuted) }
}

async function dedupe(raw) {
  if (raw.length < 2) return raw
  const d = await agent(`Merge duplicate critic findings. Two findings are duplicates when they describe the same underlying defect, even if reported from different lenses or at different severities. For each group keep one finding: the highest severity, the most specific file:line, and evidence merged from all copies. Do not drop or invent distinct findings; do not re-judge them. Findings:\n${JSON.stringify(raw)}`,
    { schema: FINDINGS, phase: 'Verify', label: `dedupe:${raw.length}`, model: 'haiku', effort: 'low' })
  return d?.findings?.length ? d.findings.filter(f => f.severity !== 'minor') : raw
}

// Round 1: full review. Round 2 (after a retry): only check the round-1 findings are resolved.
async function verify(item, impl, prior) {
  let gate, confirmed = [], rawCount = 0, resolution = null
  if (!prior) {
    const [g, ...panel] = await parallel([
      () => runGate(item, ''),
      ...ACTIVE_LENSES().map(([name, q]) => () => agent(criticPrompt(item, name, q),
        { schema: FINDINGS, phase: 'Verify', label: `critic:${name}:${item.title}`, agentType: 'critic', model: 'opus', effort: 'medium' })),
    ])
    gate = g
    const raw = panel.filter(Boolean).flatMap(p => p.findings).filter(f => f.severity !== 'minor')
    rawCount = raw.length
    const judged = await parallel((await dedupe(raw)).map(f => () => refute(f)))
    confirmed = judged.filter(j => j.survives).map(j => j.f)
  } else {
    const [g, res] = await parallel([
      () => runGate(item, '-2'),
      () => agent(`A retry was made to address these confirmed findings on the uncommitted change in ${CWD} (\`jj diff\`). For EACH (echo its \`id\`), decide from the current code whether it is now fixed, credibly rebutted (the implementer's rebuttal below is correct on the evidence), or still open. Judge only these findings — do not start a fresh review.
Findings:\n${JSON.stringify(prior.confirmed.map((f, id) => ({ id, ...f })))}
${prior.inert.length ? `Tests previously found inert under mutation: ${JSON.stringify(prior.inert)}\n` : ''}Implementer summary:\n${impl.summary}\nImplementer rebuttals:\n${impl.rebuttals || '(none)'}${STAGING}${READ_ONLY}${RAILS}`,
        { schema: RESOLUTION, phase: 'Verify', label: `resolution:${item.title}`, agentType: 'critic', model: 'opus', effort: 'medium' }),
    ])
    gate = g
    resolution = res
    // a finding stays confirmed unless the checker positively marked it fixed or rebutted
    const resolved = new Set((res?.items || []).filter(i => i.outcome !== 'open').map(i => i.id))
    confirmed = prior.confirmed.filter((f, id) => !resolved.has(id))
  }

  const envBlocked = !!gate && !gate.green && gate.cause === 'environment'
  // mutation runs ALONE, after every reader of the tree has finished; pointless on a red gate
  const mutation = gate?.green
    ? await agent(mutationPrompt(impl), { schema: MUTATION, phase: 'Verify', label: `mutation${prior ? '-2' : ''}:${item.title}`, model: 'sonnet', effort: 'medium' })
    : null
  const inert = (mutation?.results || []).filter(r => !r.wentRed)
  const pass = !!gate?.green && !!mutation?.allTestsObserveDefect && confirmed.length === 0
  log(`Verify${prior ? ' (retry)' : ''} ${item.title}: gate=${gate?.green ? 'green' : 'RED/' + (gate?.cause || '?')} inertTests=${inert.length} criticRaw=${rawCount} confirmed=${confirmed.length}`)
  return { pass, envBlocked, gate, mutation, inert, confirmed, resolution }
}

function retryNote(v) {
  return [
    v.gate?.green ? '' : `make test-local was RED (exit ${v.gate?.exitCode}, cause ${v.gate?.cause}):\n${v.gate?.tail}`,
    v.inert.length ? `Inert tests (stayed green under mutation): ${v.inert.map(r => `${r.test} [${r.mutation}]`).join('; ')} — rewrite so each observes its defect.` : '',
    ...v.confirmed.map(f => `Confirmed critic finding (${f.severity}) ${f.title} @ ${f.file || '?'}: ${f.evidence}${f.fix ? ' → ' + f.fix : ''}`),
  ].filter(Boolean).join('\n')
}

// ---------------------------------------------------------------------------
// Land / escalate / measure
// ---------------------------------------------------------------------------
async function revertAndEscalate(item, impl, why) {
  return agent(`Escalate. In ${CWD}: revert this item's uncommitted changes — the files it changed or created (${JSON.stringify(impl?.filesChanged || [])}, plus any new untracked file under the paths in \`jj diff --stat\` that this item added). The loop started on a clean tree, so every path in \`jj diff --stat\` should be this item's; if a path clearly is not (unrelated user work), leave it and say so. Use \`jj restore <paths>\`. Then edit ${item.file}: Status → "ready-for-human (escalated ${TODAY}, scratch-loop: two attempts failed)" keeping the old status after " — was: ", and add a "## Comments" entry dated ${TODAY} explaining exactly what failed:\n${why}\nCommit ONLY the issue file with jj commit -m "chore(scratch): escalate <issue> after two failed loop attempts" and a final line "${CO_AUTHOR_LINE}". Return the commit hash.${RAILS}`,
    { schema: LAND, phase: 'Land', label: `escalate:${item.title}`, model: 'sonnet', effort: 'low' })
}

async function land(item, impl, v) {
  return agent(`Land ONE finished .scratch item in ${CWD}. Diff: jj diff. Issue: ${item.file}.
This item: "${item.title}". If it is ONE UNIT of a multi-unit issue and other units in the file's "Refined" section have not landed, do NOT mark the issue done: keep "ready-for-agent" and prefix the Status with "unit N landed ${TODAY}; remaining: <units>" (previous status after " — was: "). Otherwise:
1. Update the issue file: Status → "done (implemented ${TODAY})" — or keep it open with "code landed ${TODAY}, <human step> outstanding" if the file names a Pi/live validation step — keeping the previous status after " — was: ". Add a "## Comments" entry dated ${TODAY} (scratch-loop, opus-implementer + adversarial-critic): what was done (${impl.summary}), files, tests added (${impl.testsAdded.join(', ')}), mutation-test result (${(v.mutation?.results || []).filter(r => !r.guard).length} mutations inside the diff, all red${(v.mutation?.results || []).some(r => r.guard) ? `; guard tests that do not cover this change: ${v.mutation.results.filter(r => r.guard).map(r => r.test).join(', ')}` : ''}), gate (make test-local exit ${v.gate?.exitCode})${impl.rebuttals ? `, critic findings rebutted rather than fixed (${impl.rebuttals})` : ''}, anything deferred.
2. If .scratch/README.md lists this item under "Loop-able now", strike it through with a landed note.
3. jj commit everything as ONE commit: message "<type>(<scope>): <what> (.scratch/<path>)" with a body and the final line "${CO_AUTHOR_LINE}". Then jj bookmark set main -r @-. Do NOT push.
Return the commit hash and the issue's new Status line.${RAILS}`,
    { schema: LAND, phase: 'Land', label: `land:${item.title}`, model: 'sonnet', effort: 'low' })
}

function measurePrompt(item, k) {
  return `Measurement task (run ${k}${k === 2 ? ' — an independent cross-check; do not look for another run\'s files' : ''}). Issue: ${item.file}. Decision: ${item.decision}
Do exactly the measurement the decision describes, read-only. Loki is reached via \`ssh radiobox-pi curl ...\` with a unit= label (the laptop cannot reach :3100 — see the analyse-logs skill); the NAS wake-clip corpus is mounted as documented in .scratch/wake-corpus-workflows/ and wake-false-activation-reduction/. If the access is unavailable or the offline path cannot drive the thing being measured, return ok=false with \`blocked\` describing precisely why — do NOT approximate. Write nothing into the repo. Return the method (exact queries/commands) and the result table as markdown.${RAILS}`
}

// One measurer. A blocked result is recorded as-is (on 2026-09-22 both measurers of a blocked sweep
// reached the same verdict independently). Numbers that will drive a decision get a second run + reconcile.
async function measure(item) {
  const a = await agent(measurePrompt(item, 1), { schema: MEASURE, phase: 'Measure', label: `measure1:${item.title}`, model: 'sonnet', effort: 'medium' })
  if (!a) return { ok: false, report: '(measurer failed — no output)' }
  if (!a.ok) return { ok: false, report: a.blocked || '(blocked, no reason given)' }
  const b = await agent(measurePrompt(item, 2), { schema: MEASURE, phase: 'Measure', label: `measure2:${item.title}`, model: 'sonnet', effort: 'medium' })
  if (!b || !b.ok) return { ok: true, report: `${a.method}\n\n${a.table}${a.caveats ? '\n\nCaveats: ' + a.caveats : ''}\n\nNot cross-checked: the second measurer ${b ? 'was blocked: ' + (b.blocked || '?') : 'failed'}.` }
  const rec = await agent(`Reconcile two independent measurements for ${item.file}. Run A:\n${JSON.stringify(a)}\nRun B:\n${JSON.stringify(b)}\nIf the tables agree (same counts within rounding), agree=true and produce the single report (method + table + caveats) for the issue file. If they disagree, re-run the decisive query yourself once, name which run was wrong and why, and produce the corrected report; agree=false only if it cannot be resolved. Read-only.${RAILS}`,
    { schema: RECONCILE, phase: 'Measure', label: `reconcile:${item.title}`, model: 'opus', effort: 'medium' })
  return { ok: !!rec?.agree, report: (rec?.report || '(reconciler failed)') + (rec?.discrepancies ? '\n\nDiscrepancies: ' + rec.discrepancies : '') }
}

async function landMeasurement(item, m) {
  return agent(`Record a measurement in ${CWD}. Issue: ${item.file}. Result ok=${m.ok}.
Append a "## Comments" entry dated ${TODAY} (scratch-loop measurement) containing this report verbatim:\n${m.report}\nThen set Status → ${m.ok ? '"ready-for-human (measured ' + TODAY + '; decision owed — see Comments)"' : '"needs-info (measurement blocked ' + TODAY + ' — see Comments)"'} keeping the old status after " — was: ". Strike the item through in .scratch/README.md's "Loop-able now" list if listed. jj commit only the .scratch files: "chore(scratch): record <measurement> (.scratch/<path>)" with a final line "${CO_AUTHOR_LINE}"; jj bookmark set main -r @-. Do NOT push. Return the hash.${RAILS}`,
    { schema: LAND, phase: 'Land', label: `record:${item.title}`, model: 'sonnet', effort: 'low' })
}

// ---------------------------------------------------------------------------
// Iterations — serial by design
// ---------------------------------------------------------------------------
const landed = [], escalated = [], measured = []
let stopped = null
for (const item of ordered) {
  log(`▶ ${item.title} (${item.kind})`)

  if (item.kind === 'measure') {
    phase('Measure')
    const m = await measure(item)
    const r = await landMeasurement(item, m)
    if (!r?.commit) { stopped = `record failed for ${item.file}; loop stopped`; log(stopped); break }
    ;(m.ok ? measured : escalated).push({ item: item.file, commit: r?.commit, ok: m.ok })
    continue
  }

  phase('Package')
  const pkg = await assemblePackage(item)

  phase('Implement')
  let impl = await agent(implPrompt(item, pkg), { schema: IMPL, phase: 'Implement', label: `impl:${item.title}`, agentType: 'general-purpose', model: 'opus', effort: 'low' })
  if (!impl || impl.status !== 'done') {
    const r = await revertAndEscalate(item, impl, `Implementer returned ${impl?.status || 'null'}: ${impl?.pushback || impl?.summary || 'no output'}`)
    if (!r?.commit) { stopped = `escalate failed for ${item.file} — working copy may be dirty; loop stopped`; log(stopped); break }
    escalated.push({ item: item.file, commit: r?.commit, why: impl?.pushback || impl?.status })
    continue
  }

  phase('Verify')
  let v = await verify(item, impl, null)
  if (v.envBlocked) {
    stopped = `environment red twice on ${item.file} (${v.gate?.diagnosis || '?'}) — its uncommitted diff is left in the tree for a human re-run; loop stopped`
    log(stopped); break
  }

  if (!v.pass) {
    phase('Fix')
    const note = retryNote(v)
    log(`Retry ${item.title} with a sharper spec (${v.confirmed.length} findings, ${v.inert.length} inert tests, gate ${v.gate?.green ? 'green' : 'red'})`)
    impl = await agent(implPrompt(item, pkg, note), { schema: IMPL, phase: 'Fix', label: `fix:${item.title}`, agentType: 'general-purpose', model: 'opus', effort: 'medium' })
    if (impl && impl.status === 'done') {
      v = await verify(item, impl, { confirmed: v.confirmed, inert: v.inert })
      if (v.envBlocked) {
        stopped = `environment red twice on the retry of ${item.file} (${v.gate?.diagnosis || '?'}) — diff left in the tree for a human re-run; loop stopped`
        log(stopped); break
      }
    }
    if (!impl || impl.status !== 'done' || !v.pass) {
      const r = await revertAndEscalate(item, impl, `Attempt 1:\n${note}\n\nAttempt 2: ${impl?.status || 'null'} — ${impl ? retryNote(v) : 'no output'}`)
      if (!r?.commit) { stopped = `escalate failed for ${item.file} — working copy may be dirty; loop stopped`; log(stopped); break }
      escalated.push({ item: item.file, commit: r?.commit, why: note })
      continue
    }
  }

  phase('Land')
  const r = await land(item, impl, v)
  if (!r?.commit) { stopped = `land failed for ${item.file} — working copy left dirty; loop stopped`; log(stopped); break }
  landed.push({ item: item.file, commit: r?.commit, status: r?.issueStatus })
  log(`✔ landed ${item.title} @ ${r?.commit}`)
}

// ---------------------------------------------------------------------------
// Final gate
// ---------------------------------------------------------------------------
let finalGate = null
if (FINAL_GATE && landed.length && !stopped) {
  phase('Final gate')
  finalGate = await agent(`Queue is empty. The dev stack (Fusion dev VM, dev ASR, Ollama) lives on the host this session runs on — the laptop or the Mac Studio (\`hostname -s\`); where this prompt says "laptop" read "this host", and the dev ASR port depends on the host: 8645 on the laptop, but on the Mac Studio the prod ASR owns 8645, so there the dev server is \`RADIOBOX_ASR_BIND_ADDR=0.0.0.0:8646 make asr-server-dev\` and the port to check is 8646 (deploy/fusion/README.md). PREFLIGHT the dev stack first: \`ssh -o ConnectTimeout=5 radiobox-vm true\` (if it fails, check \`"/Applications/VMware Fusion.app/Contents/Library/vmrun" list\` and start the VM headless if it is off); \`podman machine list\` (start it if stopped); \`lsof -i :8645\` (start \`make asr-server-dev\` in the background if absent and wait for the port); \`curl -s localhost:11434/api/version\` and confirm Ollama listens on all interfaces (\`lsof -nP -i :11434\` shows *:11434). If a leg is down and cannot be fixed from the laptop, return green=false with the reason — do not burn a failed run.
test-all does NOT deploy: it drives the images already on the VM. The landed commits (${landed.map(l => l.commit).join(', ')}) change image content, so this prompt explicitly authorises \`caffeinate -i make deploy-vm > /tmp/scratch-loop-deploy-vm.log 2>&1; echo EXIT=$?\` first (the dev VM only). Then run \`cd ${CWD} && caffeinate -i make test-all > /tmp/scratch-loop-final.log 2>&1; echo EXIT=$?\` (no pipe). Report exitCode, green, cause, and the last 60 lines.${RAILS}`,
    { schema: GATE, phase: 'Final gate', label: 'make test-all', model: 'sonnet', effort: 'medium' })
}

return { today: TODAY, scope: SCOPE, stopped, landed, measured, escalated, skipped, finalGate }
