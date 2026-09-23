# Label-adjudication workflow: judge the heuristic/ASR disagreements

Status: DONE 2026-08-09 — ran in two waves (166 clips then 36; judges
batched ~10 clips/agent, refuters attacking each batch's FALSE labels;
42 agents total, 0 errors, ~1.16M subagent tokens). Verdicts on the 202
disagreements: **75 true_wake / 96 false_wake / 31 uncertain** (10+
uncertains are refuter-overturned FALSE labels — the asymmetric-stakes
design working). Final corpus on the NAS
(`wake-clips/labels.csv` + `HUMAN-QUEUE.md` + `labels-meta/`):
**455 labelled (254 true / 201 false), 31-clip human queue.**

Run notes for the next execution (the monthly loop reuses this):
- Workflow args arrived as a JSON-encoded STRING on relaunch — the script
  now tolerates both (`typeof args === 'string' ? JSON.parse : ...`); keep
  that guard.
- Judges leaned hard on exactly the designed evidence: unprimed Gemma
  descriptions decided the silence/mechanical clips; "hey travis" /
  "hey java" / "the job is resumed" misrenderings rescued real wakes; one
  refuter used the span transcript_len (17 chars = "Hey Jarvis, pause")
  plus a 6.6 s retry to overturn a silence-read. Whisper-large DOES garble
  "jarvis" into "job is" on front-truncated clips (not just small.en —
  update to the old lore).
- Gemma occasionally emits degenerate prompt-echo descriptions; judges
  were told nothing about that yet discounted them — worth a line in the
  judge prompt next run.

## Why agents here

The two auto-label signals (20 s-follow-up span heuristic; fuzzy "jarvis" in
the local whisper transcript) agree on most clips — those go straight to
`labels.csv`. Where they *disagree* is exactly where per-clip judgment over
mixed evidence is needed, the items are independent, and the volume
(~60–100 clips expected of 486) is too many to hand-review but trivial to
fan out. Structured-output agents turn the disagreement pile into labels +
a small residual human queue.

## Asymmetric stakes (drives the verify stage)

The labels train the verifier (parent 03). Mislabel directions are NOT
symmetric:

- **True wake labelled FALSE** → enters verifier negatives → verifier learns
  to reject this household's actual "hey jarvis" → missed wakes. WORST case.
- **False wake labelled TRUE** → dilutes positives → verifier slightly less
  aggressive. Mild.

So the adversarial second vote targets FALSE labels only: a refuter tries to
argue the clip was a real wake. Any successful refutation ⇒ demote to the
human queue rather than risk poisoning the negatives.

## Shape

```
export const meta = {
  name: 'wake-label-adjudication',
  description: 'Judge heuristic/ASR-disagreement wake clips into labels.csv',
  phases: [
    { title: 'Adjudicate', detail: 'one judge per disagreement clip' },
    { title: 'Verify', detail: 'refute FALSE labels (asymmetric stakes)' },
  ],
}
// args: { clips: [{id, features}...] }  — features JSON per README constraint 1;
// pass the disagreement list in via args, computed by the local pre-script.
const LABEL = { type:'object', required:['label','rationale'], properties:{
  label:{enum:['true_wake','false_wake','uncertain']},
  rationale:{type:'string'}, confidence:{enum:['high','low']} }}
const VERDICT = { type:'object', required:['refuted'], properties:{
  refuted:{type:'boolean'}, reason:{type:'string'} }}

const judged = await pipeline(args.clips,
  c => agent(`Wake-clip adjudication. Evidence: ${JSON.stringify(c.features)}.
    The span heuristic and the transcript check disagree — decide true_wake
    (a person addressed the device) vs false_wake (noise/media fired the
    detector). "Dispatch happened" is NOT evidence of a true wake: noise gets
    transcribed and routed too (that is the known heuristic flaw). Weigh the
    transcript content, VAD speech ms, what the following 20 s looked like,
    and burst context. uncertain if genuinely ambiguous.`,
    {label:`judge:${c.id}`, phase:'Adjudicate', schema:LABEL, effort:'low'}),
  (verdict, c) => verdict.label !== 'false_wake' ? {c, verdict}
    : agent(`Refute this FALSE-wake label if you can: argue the clip WAS a
      real wake. Evidence: ${JSON.stringify(c.features)}. Original rationale:
      ${verdict.rationale}. A mislabelled true wake teaches the verifier to
      reject the user's own voice — refute on any plausible doubt.`,
      {label:`refute:${c.id}`, phase:'Verify', schema:VERDICT, effort:'low'})
      .then(v => ({c, verdict: v.refuted ? {...verdict, label:'uncertain',
        rationale: verdict.rationale + ' | REFUTED: ' + v.reason} : verdict}))
)
return judged.filter(Boolean).map(({c, verdict}) => ({id: c.id, ...verdict}))
```

Post-script (local, deterministic): merge into `labels.csv` with a
`label_source` column (`heuristic-agree` | `agent` | `human`), write the
human-queue sheet (clip path + transcript + span timeline) for the
`uncertain` residue. Training can then weight or exclude by source.

## Cost & model

~60–100 clips × 1–2 calls, `effort: 'low'`, small prompts — pennies-scale.
Inherit the session model; no override needed. Well inside the medium
(≤15 concurrent) size guideline via the concurrency cap; total agent count
is fine (cap is lifetime 1000).

## Success criteria

Human queue ≤ 15 clips; zero FALSE-labelled clips that a spot-check of 20
random FALSE labels overturns. Re-runnable as the corpus grows (only new
disagreements adjudicated — key on clip id).
