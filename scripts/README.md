# scripts/

Utility scripts for the Radiobox project.

---

## check-source-file-size.sh

The 800-line crossing tripwire. Run by `make test-local` / `make test-all` as
the last stage of `run_local()` (`deploy/test-all.sh`), so it never delays the
functional test results.

It compares the working tree against the checked-in baseline
[`source-file-size-baseline.txt`](source-file-size-baseline.txt) and fails when
either:

- a production source file **not** in the baseline exceeds **800** lines — a new
  crossing; or
- a file **in** the baseline exceeds its recorded anchor by more than **+100**
  lines — unbounded regrowth. (Without this clause the gate would have missed
  `bbc.rs` going 883 → 1699, because it was already over 800 when it started.)

"Production source file" means a git-known path under a first-party `src/` tree
(`crates/*`, `resolver`, `satellite`, `airplay`, `tts`, `tools/*`) with a
`.rs`/`.ts`/`.py` extension, excluding tests, fixtures and generated artefacts.
Counting includes inline `#[cfg(test)]` blocks — deliberately, since the read
cost applies to them too. A final line with no trailing newline still counts
(`wc -l` counts newline characters, so it would read such a file one line short
and let an 801-line file slip under the bound).

The preferred fix is shrink-on-touch: extract the seam you are already working
in as part of the same diff. There is no environment-variable escape hatch; the
only way to accept a size is a reviewable baseline diff:

```bash
./scripts/check-source-file-size.sh --update-baseline
```

That mode only **adds** new entries and **raises** entries that are *currently
failing*; an entry that passes keeps its anchor byte-for-byte, so accepting one
file cannot silently grant every other over-bound file a fresh +100. It also
**lowers** stale-high anchors and **drops** entries whose file fell under the
bound or vanished — both strict tightenings.

Proven by [`tests/test_check_source_file_size.sh`](tests/test_check_source_file_size.sh),
which runs the gate against throwaway git fixture repos plus one real-repo
self-check that asserts the *counts* of files checked and grandfathered (a
broken pathspec that matches nothing would otherwise exit 0).

Governing issue:
[`.scratch/archive/oversized-source-files/01-decompose-oversized-source-files.md`](../.scratch/archive/oversized-source-files/01-decompose-oversized-source-files.md)
(Decision 2 item 2, Decision 3).

---

## latency-waterfall.py

Offline latency analyser for the Radiobox voice pipeline. Reads
`radiobox.span/v1` JSON lines emitted by all three components (satellite,
orchestrator, resolver), groups them by `turn_id`, and renders:

- A per-turn ASCII waterfall showing each stage's duration
- Two headline numbers: **wake → confirmation TTS audible** and **wake → first audio byte**
- A summary table with `count | p50 ms | p95 ms | success_rate` per stage

The span schema is defined in `design/design.md` (Decision 2).
The canonical stage names and their sequence are documented in
`design/sequence-diagrams.md`.

### Capturing logs

Each component writes spans as a single JSON line to its log stream.

**Satellite (Raspberry Pi)**

```bash
# While the service is running:
journalctl -u radiobox-satellite -f | grep '"schema":"radiobox.span/v1"' >> /tmp/spans.log

# Or capture a session directly:
python3 /opt/radiobox/src/wakeword.py 2>&1 | tee /tmp/spans.log
```

**Orchestrator (Mac Studio)**

```bash
podman logs -f radiobox-orchestrator 2>&1 | grep 'radiobox.span' >> /tmp/spans.log
# Spans appear at tracing::info level with target = "radiobox.span"
```

**Resolver (VM)**

```bash
podman logs -f radiobox-resolver 2>&1 | grep '"schema":"radiobox.span/v1"' >> /tmp/spans.log
```

Concatenate files from all three components into one file for a complete turn waterfall.

### Running the collector

```bash
# Analyse a saved log file:
python3 scripts/latency-waterfall.py /tmp/spans.log

# Read from stdin (e.g. live tail):
journalctl -u radiobox-* -f | python3 scripts/latency-waterfall.py -

# Show only the 5 most recent turns:
python3 scripts/latency-waterfall.py /tmp/spans.log --top 5

# Summary table only (skip per-turn waterfalls):
python3 scripts/latency-waterfall.py /tmp/spans.log --summary-only

# Multiple files at once:
python3 scripts/latency-waterfall.py satellite.log orchestrator.log resolver.log
```

### Understanding the output

**Waterfall** — one row per span, ordered by canonical stage:

```
turn_id: aaaaaaaa-0000-4000-8000-...
stage                              dur_ms    ok  bar
────────────────────────────────────────────────────────────────────────────────
  wake.capture                         100    ok  ████████
  wake.dispatch                         50    ok  ████
  orch.recv                            300    ok  ████████████████████████
  ...

  wake → confirm TTS audible : 1250 ms
  wake → first audio byte    : 1720 ms
```

**Summary table** — aggregated across all turns in the input:

```
── Summary ─────────────────────────────────────────────────────────────────
stage                              count    p50 ms    p95 ms   success
────────────────────────────────────────────────────────────────────────
  wake.capture                         5       100       120     100%
  wake.dispatch                        5        50        60     100%
  ...
```

### Extension points

Tier 2 (MediaSelector) and Tier 3 (browser automation) spans are already
emitted with `resolver.tier2` / `resolver.tier3` stage names and will appear
automatically in the waterfall as they are exercised. Future tiers only need
to emit a `radiobox.span/v1` line with the appropriate `stage` name — no
changes to this script are required.

---

## spike-moonshine-medium.py

Phase-0 harness for [archived change `voice-tiered-asr`](../openspec/changes/archive/2026-05-09-voice-tiered-asr/).
Loads `mlx-community/moonshine-medium-streaming-fp16` via the
[`moonshine-voice`](https://pypi.org/project/moonshine-voice/) PyPI package
(Apple Silicon native, ONNX-Runtime backend) and runs every entry in
[`sounds/manifest.toml`](../sounds/manifest.toml). Reports closed-set WER,
warm p50/p95 latency, and explicit pass/fail flags for the Tiny-ONNX
failure modes (`Resume`, `Quieter`, `1Xtra`).

Gates encoded in the script (exit non-zero on any failure):

- closed-set WER ≤ 5% (live-radio + playback-control entries)
- p50 warm latency ≤ 200 ms
- Tiny-killer fixtures all transcribe non-empty

Kept post-archive because the change is parked, not abandoned — re-run this
before re-opening to refresh the baseline against your current hardware.

```bash
uv run --with moonshine-voice --python 3.12 -- \
    python3 scripts/spike-moonshine-medium.py --runs 3 --verbose
```

The 2026-05-09 baseline run lives at
[`openspec/changes/archive/2026-05-09-voice-tiered-asr/results/`](../openspec/changes/archive/2026-05-09-voice-tiered-asr/results/).


---

## check_no_session_artifacts.sh

The tracked-session-artifact tripwire. Run by `make test-local` / `make
test-all` alongside the size tripwire. Fails when any **tracked** path looks
like a browser profile or captured session state — `.bbc-profile/`, a Chromium
`Cookies` jar, `Login Data*`, `*.pma`, `resolver/test_output*.log`, or
`bbc-storage-state*.json`. Path-text matching only: nothing is opened, so it
is instant and works on a bare checkout.

Background: a live Chromium profile with BBC ID cookies was tracked in git
from 2026-05-03 until the 2026-08-30 architecture-debt survey found it
(openspec change `remove-committed-bbc-profile`, Decision 3).

Untrack an offender without losing your local copy:

```bash
git rm -r --cached <path>   # then add <path> to .gitignore
```

Accepting a false positive is a deliberate one-line edit to `PATTERNS` in the
script, in a reviewed diff. There is no environment-variable escape hatch.
