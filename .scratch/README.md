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

**Empty as of 2026-08-05**, and this time because the work is actually done,
not deferred. The two items that were blocked on a human decision on 2026-08-04
both got their answers and both landed: `vm-piper-speak-hang` (code landed, one
Pi audibility check outstanding) and `whatsapp-bridge-stability/04` (done, Loki
regression check outstanding).

`timer-improvements/06` was relabelled `ready-for-human` on 2026-08-05. Its
`ready-for-agent` label was stale — item 1 has been done since 2026-07-21,
items 2/4/5 belong to sibling issues, and the two that remain each need a
one-line decision. It kept pulling the loop back to a file with no actionable
work in it.

Relabelled off this list on 2026-08-04 after the loop actually read them:
`seek-relative-corpus` (step 1 is a Pi data pull, so it was never loop-able and
the label was pure churn).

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
- `resolver-contract-fixtures/01` — **`needs-triage`**, filed 2026-09-12 from
  the `bbc-episode-stepping` retrospective. Resolver-generated contract
  fixtures consumed by the orchestrator's wiremock stubs, plus
  deploy-at-the-group-boundary in the apply template; the play-envelope
  identity gap cost ~2.5 h and was invisible to 1,300 green tests. Needs a
  yes on the fixture location before it is loop-able.
- `librespot-connect-session-drift/01` — **`needs-triage`**, filed 2026-08-04
  from a live stop. Driftwatch signature B fired in production for the first
  time and restored the *device* but not the *queue*; needs a decision on
  whether "resume after an autonomous restart" is a new requirement on
  `spotify-connect-drift-recovery` or a change of its own.

## Awaiting validation on the box

Code shipped and confirmed *deployed*, but nobody has stood at the mic and
confirmed the symptom is gone. Cheap to close, and they will sit here forever
if nobody does.

- `vm-piper-speak-hang` — bounded Piper children; **deployed to the Pi
  2026-08-05**. Needs one listen: a long spoken reply on the kitchen speaker,
  confirmed not clipped at the end. The playback bound is `wav_duration + 5s`
  and the 5s was measured on the VM only, so a truncated reply is the signal
  that it is too tight.
- `whatsapp-bridge-stability/04` — upstream webhook gated 2026-08-05, **not yet
  deployed**. Check `{unit="radiobox-whatsapp.service"} |= "Error sending
  webhook"` goes quiet in Loki *while* an inbound command still works; silence
  alone is also what a broken bridge looks like.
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
