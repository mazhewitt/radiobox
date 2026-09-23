# False-wake taxonomy sweep: name what actually triggers us

Status: done (closed 2026-09-21, Maz — answered by the 2026-08-30 knob sweep recorded in `wake-false-activation-reduction/01`: 182/188 false wakes were daytime media or room speech, the overnight mechanical cluster is gone, VAD 0.5 shipped 2026-09-20; residual media-speech bleed is the verifier's job, `wake-false-activation-reduction/03`)

## Why agents here

We know the rate (~3/day heuristic-measured, worse in truth) and one cluster
(05:00 hour, `vad_speech_ms: 0`), but not the causal mix: appliance
transients? radio/TV bleed? speech-like babble from real conversation?
boiler ignition? Each hypothesis lives in a *different* view of the same
data — temporal patterns, acoustic stats, transcript content, playback
state, burst structure. One agent reading everything flattens those views;
parallel lens agents each look one way, blind to the others, then a
synthesis merges. Classic multi-modal sweep. The output decides which
detector knob should kill which cluster (testable prediction for the
offline sweep) and selects adversarial negatives if phase-4 custom-model
training ever happens.

## Lenses (one agent each, same input: full false-set feature JSON)

1. **Temporal** — hour/day/weekday structure; is 05:00 one source (same
   confidence band, same VAD signature) or coincidence?
2. **Acoustic** — VAD stats and clip-level audio summaries (script-computed:
   RMS, spectral centroid, duration of energy); transient vs sustained vs
   speech-like.
3. **Transcript content** — what whisper heard: silence, media speech
   (named programmes/music lyrics), household conversation fragments,
   gibberish. Media speech ⇒ playback-bleed cluster.
4. **Playback state** — cross-reference the span attr for was-audio-playing;
   bleed-during-playback vs quiet-room fires need different kills (AEC vs
   detector VAD).
5. **Burst structure** — inter-wake gaps; are false wakes solitary or do
   they cluster inside minutes (one noise source re-triggering)?

## Shape

```
export const meta = {
  name: 'false-wake-taxonomy',
  description: 'Multi-lens clustering of the labelled false-wake corpus',
  phases: [{ title: 'Lenses' }, { title: 'Synthesis' }],
}
// args: { false_clips: [features...], lenses: [{key, prompt}...] }
const CLUSTERS = { type:'object', required:['clusters'], properties:{
  clusters:{ type:'array', items:{ type:'object',
    required:['name','clip_ids','evidence','likely_source','kill_strategy'],
    properties:{ name:{type:'string'}, clip_ids:{type:'array'},
      evidence:{type:'string'}, likely_source:{type:'string'},
      kill_strategy:{enum:['detector_vad','patience','speex','verifier',
                          'aec','none_known']} }}}}}

// Barrier is genuine here: synthesis needs ALL lens outputs side by side.
const views = (await parallel(args.lenses.map(l => () =>
  agent(`${l.prompt}\nFalse-wake set: ${JSON.stringify(args.false_clips)}`,
    {label:`lens:${l.key}`, phase:'Lenses', schema:CLUSTERS})))).filter(Boolean)

const memo = await agent(`Merge these per-lens clusterings of the same
  false-wake corpus into ONE taxonomy: ${JSON.stringify(views)}. Clusters
  from different lenses that share clip_ids are the same phenomenon — name
  it once. Emit a per-cluster kill-strategy table. Then list every clip id
  in NO cluster — each must be assigned or explicitly flagged singleton.`,
  {label:'synthesis', phase:'Synthesis', effort:'high'})
return memo
```

Post-script: write `TAXONOMY.md` next to `labels.csv`. Feed the kill-strategy
table into the offline knob sweep as *predictions* (e.g. "detector-VAD 0.5
should eliminate the 05:00 cluster") — the sweep then confirms or refutes
per cluster, which is far more informative than one aggregate ROC.

## Cost & scale

~136 false clips (span-heuristic count over the corpus period; more once 01
reclassifies noise-dispatches). 5 lens agents + 1 synthesis — small; the
feature JSON (~136 × a few hundred bytes) fits every prompt. If the false
set triples, sample per lens and log what was dropped.


## Comments

- 2026-09-21 (Maz, via scratch-loop): closed without running the multi-lens sweep — the cluster→knob question it existed to answer was settled by the single-lens 2026-08-30 sweep. If false wakes after the VAD-0.5 confirmation week (ends 2026-09-27) show a new cluster, reopen with that corpus.
