export const meta = {
  name: 'scratch-loop',
  description: 'Work the ready-for-agent .scratch queue: pick, package, implement, verify (gate + mutation + critic panel + refuters), land, repeat',
  whenToUse: 'Run with Workflow({name:"scratch-loop", args:{today:"YYYY-MM-DD", scope?:"<.scratch subdir>", max?:N, finalGate?:bool}})',
  phases: [
    { title: 'Queue', detail: 'scan .scratch for ready-for-agent, re-verify loop-ability, order' },
    { title: 'Package', detail: 'spec text, sibling couplings, test surface — in parallel' },
    { title: 'Implement', detail: 'opus-implementer, TDD, no commit' },
    { title: 'Measure', detail: 'report-only items: two independent measurers, reconciled' },
    { title: 'Verify', detail: 'gate run, mutation test, 5-lens critic panel, adversarial refutation' },
    { title: 'Fix', detail: 'one retry with a sharper spec, then escalate' },
    { title: 'Land', detail: 'jj commit on main, issue file updated' },
    { title: 'Final gate', detail: 'preflight + make test-all once the queue is empty' },
  ],
}

// ---------------------------------------------------------------------------
// Args
// ---------------------------------------------------------------------------
const TODAY = (args && args.today) || 'UNKNOWN-DATE'   // Date is unavailable in scripts
const SCOPE = (args && args.scope) ? `.scratch/${args.scope}` : '.scratch'
const MAX = (args && args.max) || 99
const FINAL_GATE = !(args && args.finalGate === false)
const CWD = '/Users/mazhewitt/radiobox'

const RAILS = `
SAFETY RAILS (non-negotiable): never run make deploy-*/update-pi/pair-* or any ansible playbook; never edit files under openspec/specs/ directly (spec deltas go in openspec/changes/<name>/); never push, never force-push, never rewrite history; never touch the Pi or NAS except read-only queries where the task explicitly says so. Never pipe a gate command (make test-local | tail) — redirect to a file, check $?, then read the tail. Working directory: ${CWD}. Finish the task within your turn — never end your turn waiting for a background task notification; poll the output file in-turn instead.`

// ---------------------------------------------------------------------------
// Schemas
// ---------------------------------------------------------------------------
const QUEUE = {
  type: 'object',
  properties: {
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
  required: ['items'],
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
  },
  required: ['status', 'summary', 'filesChanged', 'testsAdded', 'testCommand'],
}

const GATE = {
  type: 'object',
  properties: { green: { type: 'boolean' }, exitCode: { type: 'integer' }, tail: { type: 'string' }, logPath: { type: 'string' } },
  required: ['green', 'exitCode', 'tail'],
}

const MUTATION = {
  type: 'object',
  properties: {
    allTestsObserveDefect: { type: 'boolean' },
    results: {
      type: 'array',
      items: {
        type: 'object',
        properties: { test: { type: 'string' }, mutation: { type: 'string' }, wentRed: { type: 'boolean' }, restoredGreen: { type: 'boolean' } },
        required: ['test', 'mutation', 'wentRed', 'restoredGreen'],
      },
    },
    treeRestoredByteIdentical: { type: 'boolean' },
  },
  required: ['allTestsObserveDefect', 'results', 'treeRestoredByteIdentical'],
}

const FINDINGS = {
  type: 'object',
  properties: {
    findings: {
      type: 'array',
      items: {
        type: 'object',
        properties: {
          title: { type: 'string' },
          file: { type: 'string' },
          severity: { type: 'string', enum: ['blocker', 'major', 'minor'] },
          evidence: { type: 'string' },
          fix: { type: 'string' },
        },
        required: ['title', 'severity', 'evidence'],
      },
    },
  },
  required: ['findings'],
}

const VERDICT = {
  type: 'object',
  properties: { refuted: { type: 'boolean' }, reason: { type: 'string' } },
  required: ['refuted', 'reason'],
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
const queue = await agent(`Scan ${SCOPE} (recursively, *.md, excluding .scratch/archive) for files whose Status line contains "ready-for-agent". For EACH candidate read the whole file and re-verify the four loop-ability criteria from the scratch-loop skill (.claude/skills/scratch-loop/SKILL.md, section 1): offline-verifiable, no open design decision, clear test surface, no cross-service HTTP contract change; also skip if a stated dependency is unshipped or input data does not exist. The label is a hint, not a guarantee.

Classify kind: "code" = a code change verified by make test-local; "measure" = a report-only task (a Loki query, a corpus sweep, a measurement written back into the issue with no product code). A "measure" item is loop-able even if it needs the Pi or NAS read-only — the human decided so; record the exact access it needs in skipReason-style prose in \`decision\`.

Quote the recorded decision verbatim in \`decision\` (Status line + the dated decision comment). If ${SCOPE}/README.md stages the items, fill readmeOrder from it (README order wins over size). sizeRank: 1 = smallest.
${RAILS}`, { schema: QUEUE, effort: 'medium' })

const ordered = queue.items
  .filter(i => i.loopable)
  .sort((a, b) => (a.readmeOrder ?? 99) - (b.readmeOrder ?? 99) || a.sizeRank - b.sizeRank)
  .slice(0, MAX)
const skipped = queue.items.filter(i => !i.loopable)
log(`Queue: ${ordered.length} loop-able, ${skipped.length} skipped (${skipped.map(s => s.file + ': ' + (s.skipReason || '?')).join('; ') || 'none'})`)

// ---------------------------------------------------------------------------
// Helpers (each is one iteration's stage; iterations run STRICTLY serially
// because every one lands a commit on main in the same working copy)
// ---------------------------------------------------------------------------
async function assemblePackage(item) {
  // barrier is correct here: the implementer prompt needs all three pieces
  const [spec, siblings, surface] = await parallel([
    () => agent(`Dispatch package, part SPEC. Issue: ${item.file}. Recorded decision: ${item.decision}
Grep openspec/specs/ for every capability this change touches and return the relevant requirement/scenario text VERBATIM with spec paths, or state explicitly that no spec covers it. Say whether the change will alter spec'd behaviour (then a delta under openspec/changes/<name>/ is part of the iteration). Return only the package text.${RAILS}`,
      { schema: TEXT, phase: 'Package', label: `spec:${item.title}`, effort: 'low' }),
    () => agent(`Dispatch package, part SIBLINGS. Issue: ${item.file}. Read every sibling .md in the same .scratch directory (and its README if any) and quote any recorded decisions, couplings or "ship together" notes that constrain this change. Also quote the relevant CONTEXT.md / design/DESIGN.md terms if they name the mechanism. Return only the package text.${RAILS}`,
      { schema: TEXT, phase: 'Package', label: `siblings:${item.title}`, effort: 'low' }),
    () => agent(`Dispatch package, part TEST SURFACE. Issue: ${item.file}. Recorded decision: ${item.decision}
Locate the code the change lands in and the existing test file(s) that exercise that boundary (Rust: crates/**/tests or #[cfg(test)]; resolver: resolver/tests/unit or tests/contract; satellite: satellite/tests). Name the exact test command for that surface (e.g. cargo test -p radiobox-orchestrator --lib <mod>, cd resolver && npx vitest run <file>, cd satellite && pytest <file>). Note any test-double that could NOT observe the defect (by-reference sinks, over-mocked HTTP). If the issue touches the resolver↔orchestrator contract, say so — that disqualifies it. Return only the package text.${RAILS}`,
      { schema: TEXT, phase: 'Package', label: `surface:${item.title}`, effort: 'low' }),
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
${retryNote ? `=== RETRY — previous attempt failed; the missing constraints are ===\n${retryNote}\n` : ''}
Rules: the spec above can be wrong — if the decision contradicts the code or the spec, STOP and return status "pushback" with the contradiction; that is a finding, not disobedience. Do NOT commit and do NOT edit the .scratch issue file — the landing stage does both. Run the focused test command, then \`make test-local > /tmp/scratch-loop-gate.log 2>&1; echo EXIT=$?\` and put the log path in gateLog. If the resolver response shape changes, regenerate contracts per CLAUDE.md. Keep the default/unchanged path byte-identical.${RAILS}`
}

async function verify(item, impl) {
  // gate + mutation + critic panel are independent reads of the same diff → parallel is a true barrier:
  // the fix/land decision needs all of them.
  const LENSES = [
    ['spec-contradiction', 'does any openspec/specs/ requirement now contradict the change, or does the change alter spec\'d behaviour without a delta under openspec/changes/?'],
    ['test-validity', 'are the new tests exercising the real boundary, or an over-mocked stand-in that would stay green with the feature broken? Name the exact double that cannot see the defect.'],
    ['deploy-rollback', 'deploy/rollback/partial-run paths: an old binary reading new state, a partial Ansible run, enable-before-image-rebuild, a container restart mid-change.'],
    ['sibling-couplings', 'cross-issue couplings: read the sibling .scratch files in the same directory and check the change does not break a recorded decision there.'],
    ['default-path-identical', 'is the default/unchanged path byte-identical? Diff the behaviour for inputs the change should not touch; look for silently widened scope.'],
  ]
  const [gate, mutation, ...panel] = await parallel([
    () => agent(`Re-run the gate independently: \`cd ${CWD} && make test-local > /tmp/scratch-loop-verify.log 2>&1; echo EXIT=$?\` (do not pipe). Report exitCode, green, and the last 40 lines. NB per memory: from a secondary jj workspace the LAST leg (size-gate self-test) can be a false red; read per-leg results. Concurrent test runs collide — if another gate is running, wait for it.${RAILS}`,
      { schema: GATE, phase: 'Verify', label: `gate:${item.title}`, effort: 'low' }),
    () => agent(`Mutation-test the NEW tests only. Diff: \`jj diff\` (or git diff) in ${CWD}. Tests claimed: ${JSON.stringify(impl.testsAdded)}. For each new test: delete or invert the branch it claims to cover, run its focused command (${impl.testCommand}), confirm RED, restore the file BYTE-IDENTICALLY (copy the original aside first, cmp after), confirm GREEN. Report every test that stayed green under mutation — that test is inert. Leave the tree exactly as you found it; verify with jj diff --stat before and after being identical.${RAILS}`,
      { schema: MUTATION, phase: 'Verify', label: `mutation:${item.title}`, effort: 'medium' }),
    ...LENSES.map(([name, q]) => () => agent(`You are one lens of a critic panel over an uncommitted change in ${CWD}. Lens "${name}": ${q}
Read the diff (jj diff) and the issue ${item.file}; the recorded decision is: ${item.decision}
Return only evidence-backed findings (file:line + what breaks). Severity: blocker = must not land; major = fix before landing; minor = note. Empty findings is a valid answer.${RAILS}`,
      { schema: FINDINGS, phase: 'Verify', label: `critic:${name}:${item.title}`, agentType: 'critic', effort: 'medium' })),
  ])

  const raw = panel.filter(Boolean).flatMap(p => p.findings).filter(f => f.severity !== 'minor')
  // adversarial refutation: each non-minor finding faces 2 independent refuters; survives unless both refute
  const judged = await parallel(raw.map(f => () =>
    parallel([0, 1].map(k => () => agent(`Try to REFUTE this critic finding against the actual diff in ${CWD} (refuter ${k + 1}, work independently): "${f.title}" — ${f.evidence}. Default to refuted=true if you cannot reproduce the concern from the code.${RAILS}`,
      { schema: VERDICT, phase: 'Verify', label: `refute${k + 1}:${f.title.slice(0, 40)}`, effort: 'medium' })))
      .then(vs => ({ f, survives: vs.some(v => !v || !v.refuted) }))))  // a failed refuter never counts as a refutation
  const confirmed = judged.filter(j => j.survives).map(j => j.f)
  const inert = (mutation?.results || []).filter(r => !r.wentRed)
  const pass = !!gate?.green && !!mutation?.allTestsObserveDefect && confirmed.length === 0
  log(`Verify ${item.title}: gate=${gate?.green ? 'green' : 'RED'} inertTests=${inert.length} criticRaw=${raw.length} confirmed=${confirmed.length}`)
  return { pass, gate, mutation, inert, confirmed }
}

function retryNote(v) {
  return [
    v.gate?.green ? '' : `make test-local was RED (exit ${v.gate?.exitCode}):\n${v.gate?.tail}`,
    v.inert.length ? `Inert tests (stayed green under mutation): ${v.inert.map(r => `${r.test} [${r.mutation}]`).join('; ')} — rewrite so each observes its defect.` : '',
    ...v.confirmed.map(f => `Confirmed critic finding (${f.severity}) ${f.title} @ ${f.file || '?'}: ${f.evidence}${f.fix ? ' → ' + f.fix : ''}`),
  ].filter(Boolean).join('\n')
}

async function revertAndEscalate(item, why) {
  return agent(`Escalate. In ${CWD}: revert every uncommitted change (jj restore, or git checkout -- + remove new untracked files; confirm jj diff --stat is empty). Then edit ${item.file}: Status → "ready-for-human (escalated ${TODAY}, scratch-loop: two attempts failed)" keeping the old status after " — was: ", and add a "## Comments" entry dated ${TODAY} explaining exactly what failed:\n${why}\nCommit ONLY the issue file with jj commit -m "chore(scratch): escalate <issue> after two failed loop attempts" ending with the Co-Authored-By line. Return the commit hash.${RAILS}`,
    { schema: LAND, phase: 'Land', label: `escalate:${item.title}`, effort: 'low' })
}

async function land(item, impl, v) {
  return agent(`Land ONE finished .scratch item in ${CWD}. Diff: jj diff. Issue: ${item.file}.
1. Update the issue file: Status → "done (implemented ${TODAY})" — or keep it open with "code landed ${TODAY}, <human step> outstanding" if the file names a Pi/live validation step — keeping the previous status after " — was: ". Add a "## Comments" entry dated ${TODAY} (scratch-loop, opus-implementer + critic panel): what was done (${impl.summary}), files, tests added (${impl.testsAdded.join(', ')}), mutation-test result (${v.mutation?.results?.length || 0} mutations all red), gate (make test-local exit ${v.gate?.exitCode}), anything deferred.
2. If .scratch/README.md lists this item under "Loop-able now", strike it through with a landed note.
3. jj commit everything as ONE commit: message "<type>(<scope>): <what> (.scratch/<path>)" with a body and the line "Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>". Then jj bookmark set main -r @-. Do NOT push.
Return the commit hash and the issue's new Status line.${RAILS}`,
    { schema: LAND, phase: 'Land', label: `land:${item.title}`, effort: 'low' })
}

async function measure(item) {
  // two independent measurers, then a reconciler — numbers only land if they agree or the discrepancy is explained
  const runs = await parallel([0, 1].map(k => () => agent(`Measurement task (run ${k + 1} of 2, work independently; do not look for another run's files). Issue: ${item.file}. Decision: ${item.decision}
Do exactly the measurement the decision describes, read-only. Loki is reached via \`ssh radiobox-pi curl ...\` with a unit= label (the laptop cannot reach :3100 — see the analyse-logs skill); the NAS wake-clip corpus is mounted as documented in .scratch/wake-corpus-workflows/ and wake-false-activation-reduction/. If the access is unavailable or the offline path cannot drive the thing being measured, return ok=false with \`blocked\` describing precisely why — do NOT approximate. Write nothing into the repo. Return the method (exact queries/commands) and the result table as markdown.${RAILS}`,
    { schema: MEASURE, phase: 'Measure', label: `measure${k + 1}:${item.title}`, effort: 'medium' })))
  const ok = runs.filter(Boolean).filter(r => r.ok)
  if (ok.length === 0) return { ok: false, report: runs.filter(Boolean).map(r => r.blocked || '(no result)').join('\n---\n') }
  const rec = await agent(`Reconcile two independent measurements for ${item.file}. Run A:\n${JSON.stringify(runs[0])}\nRun B:\n${JSON.stringify(runs[1])}\nIf both ok and the tables agree (same counts within rounding), agree=true and produce the single report (method + table + caveats) for the issue file. If they disagree, re-run the decisive query yourself once, name which run was wrong and why, and produce the corrected report; agree=false only if it cannot be resolved. Read-only.${RAILS}`,
    { schema: RECONCILE, phase: 'Measure', label: `reconcile:${item.title}`, effort: 'high' })
  return { ok: rec.agree, report: rec.report + (rec.discrepancies ? '\n\nDiscrepancies: ' + rec.discrepancies : '') }
}

async function landMeasurement(item, m) {
  return agent(`Record a measurement in ${CWD}. Issue: ${item.file}. Result ok=${m.ok}.
Append a "## Comments" entry dated ${TODAY} (scratch-loop, two independent measurers + reconciler) containing this report verbatim:\n${m.report}\nThen set Status → ${m.ok ? '"ready-for-human (measured ' + TODAY + '; decision owed — see Comments)"' : '"needs-info (measurement blocked ' + TODAY + ' — see Comments)"'} keeping the old status after " — was: ". Strike the item through in .scratch/README.md's "Loop-able now" list if listed. jj commit only the .scratch files: "chore(scratch): record <measurement> (.scratch/<path>)" + Co-Authored-By line; jj bookmark set main -r @-. Do NOT push. Return the hash.${RAILS}`,
    { schema: LAND, phase: 'Land', label: `record:${item.title}`, effort: 'low' })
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
  let impl = await agent(implPrompt(item, pkg), { schema: IMPL, phase: 'Implement', label: `impl:${item.title}`, agentType: 'opus-implementer', effort: 'low' })
  if (!impl || impl.status !== 'done') {
    const r = await revertAndEscalate(item, `Implementer returned ${impl?.status || 'null'}: ${impl?.pushback || impl?.summary || 'no output'}`)
    if (!r?.commit) { stopped = `escalate failed for ${item.file} — working copy may be dirty; loop stopped`; log(stopped); break }
    escalated.push({ item: item.file, commit: r?.commit, why: impl?.pushback || impl?.status })
    continue
  }

  phase('Verify')
  let v = await verify(item, impl)

  if (!v.pass) {
    phase('Fix')
    const note = retryNote(v)
    log(`Retry ${item.title} with a sharper spec (${v.confirmed.length} findings, gate ${v.gate?.green ? 'green' : 'red'})`)
    impl = await agent(implPrompt(item, pkg, note), { schema: IMPL, phase: 'Fix', label: `fix:${item.title}`, agentType: 'opus-implementer', effort: 'medium' })
    if (impl && impl.status === 'done') v = await verify(item, impl)
    if (!impl || impl.status !== 'done' || !v.pass) {
      const r = await revertAndEscalate(item, `Attempt 1:\n${note}\n\nAttempt 2: ${impl?.status || 'null'} — ${impl ? retryNote(v) : 'no output'}`)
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
  finalGate = await agent(`Queue is empty. PREFLIGHT the dev stack first: ssh radiobox-vm true; lsof -i :8645 (start make asr-server-dev in the background if absent and wait for the port); curl -s localhost:11434/api/version. If any leg is down and cannot be fixed from the laptop, report it and return green=false with the reason — do not burn a failed run. Otherwise run \`cd ${CWD} && caffeinate -i make test-all > /tmp/scratch-loop-final.log 2>&1; echo EXIT=$?\` (no pipe), report exitCode, green, last 60 lines. NB test-all does NOT deploy: it drives already-deployed VM images, so an image-content change needs deploy-vm first — if the landed commits touched resolver/ or satellite/ or crates/, run make deploy-vm before test-all.${RAILS}`,
    { schema: GATE, phase: 'Final gate', label: 'make test-all', effort: 'low' })
}

return { today: TODAY, scope: SCOPE, stopped, landed, measured, escalated, skipped, finalGate }
