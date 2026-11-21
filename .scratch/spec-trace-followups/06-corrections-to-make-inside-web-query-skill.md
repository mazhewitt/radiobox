# Three spec corrections that must be made inside the `web-query-skill` change

Status: ready-for-human (2026-11-22 — needs doing by whoever finishes `web-query-skill`, on that change's branch, before it is archived)
Priority: low
Reported: 2026-11-22
Reporter: claude (spec-trace run 1)

## Why these were not corrected directly

Spec-trace run 1 found three stale scenarios where the code is the intended
behaviour. Normally the main spec is corrected on the spot. These three sit in
requirements that the open change `web-query-skill` restates in its deltas, and
`openspec archive` replaces a MODIFIED requirement wholesale. A correction made
only in `openspec/specs/` would be undone when the change is archived. The
change's delta also differs between `main` and the `web-query` bookmark, so
editing it on `main` would conflict with the work in progress.

So: make each correction in the `web-query-skill` delta (and it reaches the
main spec at archive), or, if the change is archived first, in the main spec
afterwards.

## The corrections

Each has a full replacement scenario in `proposed_spec_text` in the verdicts
file named, with the evidence.

1. `speech-understanding/no-tool-matches-the-utterance`
   (`.scratch/spec-traceability/runs/run1-core-voice/speech-understanding/chunk-01/verdicts.json`).
   The spec says the system exits non-zero with an error that includes
   `heard_text`. Since `527da08c` a no-route `/listen` turn returns HTTP 200
   with `ok: false`, no tool and a `no_speech` result, and the later
   spoken-feedback requirement in the same spec defines what the user hears.
   The `web-query-skill` delta restates the old text.
2. `skill-routing/aggregator-order-is-preserved-with-waste-collection-appended`
   (`.../skill-routing/chunk-02/verdicts.json`). The list stops at
   `waste-collection`; the pinned test also has `help` last, and
   `control_lights` at slot 10 when lights are configured.
3. `skill-routing/dispatch-order-is-preserved-with-waste-collection-appended`
   (same file). The real order also has `speaker-zone` after
   `playback-control`, `reclaim-speaker` after `spotify`, and `help` last.

For 2 and 3 the change adds its own skill to these lists, so write the lists as
they will be once `web-query-skill` lands, and check them against the pinned
tests in `crates/radiobox-orchestrator/src/skills/assembly_snapshot_tests`.

## Comments
