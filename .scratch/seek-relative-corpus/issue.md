# Add picker corpus rows for SeekRelative once we have real activations

Status: needs-info (relabelled 2026-08-04 — mislabelled `ready-for-agent` since
filing. Step 1 is "pull recent activations from the Pi", so this is not
offline-verifiable and the scratch-loop can never pick it up. It becomes
loop-able the moment someone drops the filtered rows into this directory; until
then the label was only causing the loop to re-read and re-skip it.)
Reported: 2026-05-22
Reporter: mazda (surfaced during /opsx:apply add-time-based-seek)

## Why this isn't done in `add-time-based-seek`

Per [[feedback_picker_corpus_actual_family_phrasings]] we don't pad
`picker_aug.csv` with synthetic synonyms — the corpus stays narrow until
we see real family utterances that the regex fast-path missed. The
`add-time-based-seek` regex covers the bounded grammar
("rewind/forward/skip ahead/skip back/go back/fast forward <duration>"),
so most utterances should never reach the picker.

## What to do once the feature is live

1. Pull recent activations from the Pi (
   `mazhewitt@radiobox-pi:/var/lib/containers/storage/volumes/radiobox-activations/_data/`).
2. Filter for `intent.tool == "playback_control"` AND
   `intent.args.action == "seek_relative"` AND `via == "llm_aggregator"`
   (i.e. utterances the regex did NOT claim).
3. Read the `transcript` field on each row. Phrasings that map to
   `seek_relative` but the regex misses are candidates for picker corpus
   rows under the `playback-control` skill.
4. Add the real phrasings to
   `crates/radiobox-orchestrator/data/activations-corpus/playback_control/seek_relative_*.json`
   (one file per anchor utterance), then retrain via the existing
   activations-corpus pipeline.

## Don'ts

- Don't seed synthetic phrasings like "go backwards five minutes" /
  "rewind it five mins" / "back five minutes please" — they aren't
  representative of how this family actually speaks.
- Don't add rows to `picker_aug.csv` directly; the activations-corpus
  flow is the canonical entry point.

## Related

- OpenSpec change: `openspec/changes/add-time-based-seek/` (task 11.1
  defers picker corpus to this issue).
- [[feedback_picker_corpus_actual_family_phrasings]] — guidance.
- `docs/agents/issue-tracker.md` — how `.scratch/` items get promoted.
