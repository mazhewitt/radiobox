# Kev ranker fixture

Recorded calls to a real Kev-4B server, replayed by `make test-local` so that no
test needs Kev (`openspec/changes/kev-ranker`, design D8).

**Never hand-edit these files.** Regenerate them and read the diff.

## What is here

- `caseNN-orderM.json`: one file per call. 22 queries (the ranker cases in
  `.scratch/kev-decision-model/spike/cases.py`), each in 4 candidate orders, so 88 files.
  - `request_body`: the exact bytes posted. The Rust client's request must equal
    this string, which pins the option order (titles as given, `none` last).
  - `request`: the same request, parsed, for reading.
  - `response`: Kev's reply, unchanged.
  - `query`, `candidates`, `accept`, `src`, `case`, `order`: the case the call
    came from. `accept` lists the right outcomes; `"none"` means a refusal is right.
- `_meta.json`: the capture date, the model card the server reported (run, base,
  backend, temperature) and the totals.

## Regenerate

```
python3 scripts/kev_ranker_fixture.py http://<kev host>:8009
```

Add `--check` to capture and print the totals without writing. The script refuses
to write unless the server reports the pinned temperature (2.41 ± 0.01).

The capture must come from the pinned Kev: commit `0fe8fc97`, weights
`jaredpalmer/kev-4b@6cfce5c2…` (`deploy/ansible/inventory/group_vars/mac_studios.yml`).
The totals to expect are the spike's: 84 right, 2 wrong plays, 2 false refusals,
and 18 of 20 must-refuse calls refused. Different totals from the same pins are a
finding, not a new baseline: stop and report them. After a deliberate change of
commit, weights or request shape, the expected band counts in the tests change
too, on purpose.
