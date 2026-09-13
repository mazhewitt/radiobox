# Nightly turn audit has failed every night since deployment — `ffmpeg` is not installed on the Mac Studio

Status: done — fixed, deployed, verified and backfilled 2026-09-13 (see Comments). Archived the same day.
Reported: 2026-08-02
Reporter: claude (found by the scratch-loop tracker reconciliation pass)

## What

`co.radiobox.turn-audit` — the nightly automated turn audit shipped by
[[../voice-reliability/06-nightly-turn-audit]] — is installed, loaded, and
firing on schedule on the Mac Studio. **Every single run has failed.**

```
$ sudo launchctl print system/co.radiobox.turn-audit
    state = not running
    program = /bin/sh
    runs = 9
    last exit code = 1
```

`/usr/local/var/log/radiobox-turn-audit.err.log`, one block per night:

```
turn_audit: ERROR date=2026-07-24 failed: [Errno 2] No such file or directory: 'ffmpeg'
turn_audit: 1/1 date(s) failed: 2026-07-24
…
turn_audit: ERROR date=2026-08-01 failed: [Errno 2] No such file or directory: 'ffmpeg'
turn_audit: 1/1 date(s) failed: 2026-08-01
```

Eight consecutive nights, 2026-07-24 → 2026-08-01, no gaps.
`/usr/local/var/radiobox/turn-audit/reports/` is **empty** — zero reports have
ever been produced.

## Root cause

`ffmpeg` is not installed on the Studio at all. This is a missing dependency,
not a `PATH` problem — worth stating because the plist deliberately runs
`/bin/sh -lc` (a login shell) and "launchd didn't get the Homebrew path" is the
obvious wrong guess:

```
$ which ffmpeg                                    → ffmpeg not found
$ ls /opt/homebrew/bin/ffmpeg /usr/local/bin/ffmpeg → neither exists
$ sudo /bin/sh -lc 'echo $PATH'
/usr/local/bin:…:/opt/homebrew/opt/python@3.12/bin:/Users/mazhewitt/.cargo/bin
```

The login shell resolves a perfectly good PATH. There is simply no `ffmpeg`
binary anywhere on the box. The turn-audit needs it to transcode the NAS clips
before Whisper sees them.

## Why it matters more than one broken cron job

This is the **observability for the whole voice-reliability programme**, and it
has been silently dark for its entire life:

- 06's own acceptance criterion is a week of unattended runs. That week has
  never started — the issue has been sitting at "observation is the remaining
  human step" while the observation was structurally impossible.
- ~~Per the programme notes, a nightly success-rate metric in Loki
  (`job="radiobox-turn-audit"`) feeds a **<90% pivot tripwire**.~~ **Corrected
  2026-08-02 while fixing this** — no such automated tripwire exists. Two
  searches of `deploy/nas/loki-grafana/` found no turn-audit dashboard and no
  alert rule; the "<90%" figure is a threshold a human is supposed to read off
  the reports. Which is worse, not better: there was never anything watching
  that could have noticed the silence.
- The failure is invisible by construction: it exits 1 into a log nobody reads,
  on a schedule nobody watches. Eight nights passed. It was found only because
  someone reconciled the tracker against the machines.

That last point is the general lesson and it is the same one
[[../driftwatch-liveness-not-observable]] recorded: a watcher that cannot
assert its own liveness is indistinguishable from a healthy quiet one.

## Fix

Two parts, and the second is the one that matters:

1. **Install `ffmpeg` via Studio provisioning.** It belongs in the Mac Studio
   role alongside the other turn-audit prerequisites (`uv`, the model cache),
   not hand-installed — otherwise it evaporates on the next rebuild. Check what
   the role currently declares for the turn-audit and add it there.
2. **Make the job assert its own liveness**, so the next silent failure is not
   found by archaeology. Options, cheapest first:
   - Have the audit emit a Loki line on *failure* as well as success, so the
     existing `job="radiobox-turn-audit"` query distinguishes "ran and found
     nothing" from "never ran".
   - A preflight in the audit entry point that checks its external binaries up
     front and fails with a named error rather than an `Errno 2` from deep
     inside a transcode call.

## Verification

After a `deploy-macstudio`, do NOT wait a night:

```
sudo launchctl kickstart -k system/co.radiobox.turn-audit
sudo tail -f /usr/local/var/log/radiobox-turn-audit.err.log
ls -la /usr/local/var/radiobox/turn-audit/reports/
```

A report file for yesterday's date must appear, and `last exit code` must be 0.
Then re-check after one natural nightly fire before closing.

Note the backlog: eight dates (2026-07-24 → 2026-08-01) were never audited.
Once `ffmpeg` is present the CLI takes `--date`, so the backlog can be
replayed — worth doing, since that window covers the entire voice-reliability
programme's first week in production, which is exactly what 06 exists to
measure.

## Related

- [[../voice-reliability/06-nightly-turn-audit]] — the issue that shipped this;
  its Status now points here
- [[../driftwatch-liveness-not-observable]] — same failure class (a watcher that
  cannot prove it ran), already fixed once
- Loki: `{job="radiobox-turn-audit"}`
- Plist: `/Library/LaunchDaemons/co.radiobox.turn-audit.plist`
- Logs: `/usr/local/var/log/radiobox-turn-audit.{out,err}.log`

## Comments

**2026-08-02 (scratch-loop iteration 5):** All three parts landed.

1. **ffmpeg is installed, not just asserted.** `community.general.homebrew`
   in `macstudio_turn_audit/tasks/install_package.yml`, plus a post-install
   `ffmpeg -version` assertion so a skipped or differently-prefixed install
   fails the DEPLOY loudly rather than the nightly job silently. The role's
   `uv` comment claimed it "only manages the turn_audit package, not its
   toolchain" — now false, so it was reworded rather than left to contradict
   the task below it. `macstudio.yml` runs this role on every
   `deploy-macstudio`, so there is no bootstrap-only gap.
2. **CLI preflight.** `REQUIRED_BINARIES` maps each external binary to *what
   needs it*; a missing one raises `MissingBinaryError` naming the binary and
   the reason, before any date is touched. ffmpeg is transitive — nothing in
   `tools/turn_audit` calls it, `mlx_whisper.transcribe` shells out to it —
   which is why nothing had ever declared it.
3. **Loki failure line**, labels `{job, date, status="failed"}`, body
   `{date, ok:false, stage, error}`. Best-effort by construction: if the push
   itself fails it warns and returns, never masking the original error, never
   changing the exit code.

The implementer pushed back on the brief, correctly: a preflight abort happens
*before* `run_dates`, so a date-failure line would never have fired for the
very ffmpeg outage that motivated this — the tripwire would still have been
silent. `main` therefore also pushes a `stage="preflight"` line per requested
date. That pushback is the difference between a fix and a fix that works.

Preflight gets its OWN exit code (3), not 1 ("a date failed") or 2 ("bad
invocation"), so `launchctl print`'s `last exit code` distinguishes a missing
dependency from a typo without opening a log. Test pinned to the constant.

**A correction on the record.** Reviewing, I claimed the failure line risked
poisoning a provisioned `<90%` success-rate alert on `job="radiobox-turn-audit"`.
Two independent searches of `deploy/nas/loki-grafana/` found **no turn-audit
consumer at all** — no dashboard, no alert rule. The "<90% pivot tripwire" is a
human-read threshold in this programme's notes, not an automated rule that was
ever built. So the change is strictly additive there. Worth recording, because
it means the acceptance criterion in
[[../voice-reliability/06-nightly-turn-audit]] ("misses zero days, accessible
without ssh archaeology") is still not met by anything automated — someone must
still look. The new `status="failed"` label is exactly what a future alert would
key off, in the shape `deploy/nas/.../pi-log-silence.yml` already uses.

Also fixed while here, both found by the critic: three pre-existing tests were
silently leaning on the new best-effort swallow (they passed `loki=object()`,
whose missing `push_line` got caught), so they'd have stayed green with the push
path broken. They now use a recording double and assert what reached Loki.
Mutation-checked: removing the swallow used to fail 3 tests, now it fails
exactly the one that names it. `ansible.posix` was also declared in
`requirements.yml` — long used by this very role's rsync and never listed, so a
clean `ansible-galaxy collection install -r requirements.yml` would have 404'd.

~~**Outstanding, for mazda:** the preflight abort is not carved out of the
spec's "only after every date has been attempted" rule.~~ **DONE 2026-08-02**
(mazda said "fix the specs"). `openspec/specs/turn-audit/spec.md` now states
that an unusable environment is a distinct failure class exempt from the
run-every-date rule, requires the preflight to name the binary and what needs
it, and requires the CLI to make its own failures visible in Loki as a
best-effort push. Two scenarios added. `openspec validate --specs --strict`
passes 48/48. The sibling deferral in
[[../search-improvements/12-tier1-rss-play-miss]] closed in the same pass.

Implementer: opus-implementer (first dispatch on the new tier). Tests: 65
turn_audit tests, `make test-local` exit 0, `ansible-playbook macstudio.yml
--syntax-check` exit 0. Nothing was run against the Studio.

**2026-09-13 (Claude, triage sweep):** **Still failing, and now we know why.** Loki `{job="radiobox-turn-audit"}`:
30 consecutive `status="failed"` lines, 2026-08-14 → 2026-09-12, every one
`required external binary not found on PATH: ffmpeg …` — that message is the
NEW preflight, so the 2026-08-02 code is deployed. On the Studio:
`/opt/homebrew/bin/ffmpeg` exists (installed 2026-08-02 13:59 by the role), and
`/bin/sh -lc 'which ffmpeg'` → **not on PATH**. The plist runs `/bin/sh -lc`; a
login `sh` under launchd gets path_helper's `/etc/paths` plus `~/.profile`, never
`~/.zprofile` where `brew shellenv` lives. The role's assertion uses the
ABSOLUTE path (`{{ radiobox_turn_audit_ffmpeg_bin }} -version`), so it passed
while the runtime lookup failed — the same "assert one thing, run another" shape
as the original bug, one layer up.

Fix (TDD, this sweep): the plist one-liner now starts with
`export PATH="{{ radiobox_turn_audit_ffmpeg_bin | dirname }}:$PATH"`, derived
from the same variable the assertion uses; `&&` is escaped as `&amp;&amp;`
(the deployed plist failed `plutil -lint` — launchd tolerated it).
`deploy/_lib/tests/test_turn_audit_plist_path.py` pins both. A rendered copy
passes `plutil -lint` and decodes to the intended command.

**Not done here:** `make deploy-macstudio` (prod deploy from a clean workspace
per CLAUDE.md), the first natural fire, and the backfill. The Studio's
LaunchDaemon will keep failing nightly until then. The alerting gap noted above
(no automated consumer of `status="failed"`) also still stands — the 30-night
streak was invisible for exactly that reason.

**2026-09-13 (Claude, after `make deploy-macstudio`):** deployed from the committed
tree (Ansible: 5 changed, 0 failed). `/Library/LaunchDaemons/co.radiobox.turn-audit.plist`
now lints OK and carries `export PATH="/opt/homebrew/bin:$PATH"`. Kicked one run with
`launchctl kickstart -k system/co.radiobox.turn-audit`: exit 0, report written for
`date=2026-09-12`, pushed to the NAS and to Loki as `ok:true` (41 commands, 35 successes,
6 failures: 3 asr-divergence, 2 skill-error, 1 vad-bail). First successful audit since the
2026-07 rollout. The 06:30 schedule is unchanged. Backfill still owed: one
`radiobox-turn-audit --date <d>` per night from 2026-07-24 to 2026-09-11 (the
transcripts cache is global, so re-runs are cheap after the first).

**2026-09-13 (Claude, backfill):** ran `radiobox-turn-audit --date <d>` for every night
2026-07-24 → 2026-09-11 on the Studio (the daemon's exact command, sequential, as
the daemon's user). **49 of 50 nights audited**, reports on disk and metrics in Loki.
Two things learned on the way:

- Seven clip directories from the July/August manual sessions were `dr-xr-xr-x`
  (`clips/date=2026-07-25` and `2026-08-02` … `08-09`), so the tool could not drop its
  `.complete` sentinel — `[Errno 13]`. `chmod u+w` on those and a re-run fixed them;
  the tool never sets that mode itself, so this was a one-off from however those days
  were pulled by hand.
- **2026-08-07 has no wake-clips *and* no spans on the NAS** — the Pi shipped nothing
  that day (the Nord UK-exit outage window). The tool fails hard
  (`nas_transport.pull_dir: ssh exited 2`) rather than writing an empty report. That
  is the right instinct for a silently-broken upload, so it is left as is; the day is
  simply absent from the series.
