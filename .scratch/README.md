# `.scratch/` — the incoming work funnel

Informal tier of the two-tier tracker (see `docs/agents/issue-tracker.md`).
Anything here is either still being triaged or waiting on a decision; formal
work lives in `openspec/changes/`. Labels are defined in
`docs/agents/triage-labels.md`.

**This index is a map, not a source of truth.** The `Status:` line inside each
file wins. Regenerate the counts below with:

```sh
grep -rl "^Status: ready-for-agent" .scratch --include="*.md" | grep -v /archive/
```

## Loop-able now (`ready-for-agent`)

These are the ones the scratch-loop can pick up without a human first.

**Empty as of 2026-08-04.** Not because the work is done — because every
remaining item needs a decision a human has to make. The loop read all four
candidates that day and disqualified each on its own terms; see the
"Relabelled" note below and each file's Status line. Three short answers
(`whatsapp-bridge-stability/04` ×2, `vm-piper-speak-hang` ×1) would put two
genuinely small implementation items back on this list.

Relabelled off this list on 2026-08-04 after the loop actually read them:
`whatsapp-bridge-stability/04` (its gating precondition evaluates false and its
recorded mechanism doesn't exist — two one-line decisions needed);
`vm-piper-speak-hang` (diagnosis done — the stall is `pw-play`, and `/speak`
awaits both children unbounded; needs one decision on the timeout bound's
shape); and `seek-relative-corpus` (step 1 is a Pi data pull, so it was never
loop-able and the label was pure churn). `timer-improvements/06` keeps its
label because item 1 is genuinely done, but everything left in it needs a
decision first.

Landed by the loop on 2026-08-02 and no longer on this list:
`resolver-dependabot-highs/01`, `search-improvements/13`,
`oversized-source-files/01`. Downgraded the same day for an undecided delivery
mechanism: `studio-ollama-serve-wedge/` follow-up 1 and
`pi-wifi-dropoff-and-silence-alert/` fix 1 (both now `ready-for-human`).

## Waiting on a human decision (`ready-for-human` / `needs-info`)

Not loop-able — each needs a judgement, hardware, or data that does not exist
yet. Notable ones:

- `search-improvements/04-spotify-side.md` — gated on **Gate 1**, one
  activations pull off the live host. Settles A's thresholds and C's premise
  together; pull once, resolve both.
- `search-improvements/11-bbc-intent-live-radio-misfire.md` — **re-decision
  needed.** Its recorded fix was found unimplementable 2026-08-02 (both station
  vocabularies are already anchored closed sets), so the choice is layer 1
  (prompt) vs a deterministic pre-claim vs layer 3.
- `clarify-vague-request-ollama-0311/` — pinned to Ollama 0.30.8, user-approved.
- `wake-false-activation-reduction/02`, `03` — blocked on ~2 weeks of labelled
  clip data.
- `corpus-replay-per-quant-ci-gating/` — deferred, runner capacity.
- `openwakeword-late-fire-tuning/` — blocked on instrumentation data.
- `librespot-connect-session-drift/01` — **`needs-triage`**, filed 2026-08-04
  from a live stop. Driftwatch signature B fired in production for the first
  time and restored the *device* but not the *queue*; needs a decision on
  whether "resume after an autonomous restart" is a new requirement on
  `spotify-connect-drift-recovery` or a change of its own.

## Awaiting validation on the box

Code shipped and confirmed *deployed*, but nobody has stood at the mic and
confirmed the symptom is gone. Cheap to close, and they will sit here forever
if nobody does.

- `voice-reliability/01`–`05` — deployed + reconciled 2026-08-02
- `voice-reliability/06` — the nightly turn audit; its `ffmpeg` blocker was
  fixed and deployed 2026-08-02, so its acceptance week can finally start.
  **Backlog: 2026-07-24 → 2026-08-01 was never audited** and is replayable
  with `--backfill`.
- `boop-then-nothing-listens/01`, `03`; `wake-warmup-boop-race/01`;
  `span-archive-missing-orchestrator-spans/01`;
  `whatsapp-bridge-stability/01`, `02`; `wake-false-activation-reduction/01`

## Long-running programmes

- `search-improvements/` — the big one; has its own `README.md` with the state
  of play, the decision log (D1–D14) and a forwarding map. **Read that first.**
- `self-healing-unattended-operation/` — epic, partly shipped
- `voice-reliability/`, `voice-help/`, `timer-improvements/`,
  `whatsapp-bridge-stability/` — each has a README staging its issues in
  dependency order, and **that order beats smallest-first**

## `archive/`

Closed work, kept for history. A directory moves here when every issue in it is
closed; if one residual remains, the residual is hoisted into a live directory
*first* so archiving cannot bury it (done 2026-08-02 for
`xvf3800-pcm-resets-on-usb-enum` → `volume-set-perceptual-feel/02`).

Archived files keep their original inbound links from `openspec/changes/archive/`
— those are historical records and are deliberately left unedited. Links from
*live* `.scratch/` files are repointed at the archive path.

## Conventions worth not re-learning

- One issue per directory, files numbered `NN-short-name.md`
- `Status:` near the top; conversation appends under `## Comments`
- A decision recorded in a file **can expire.** Three were found stale on
  2026-08-02 alone, each correct when written and invalidated by a capability
  that landed later. If a decision rests on something being impossible, say
  what would reopen it.
