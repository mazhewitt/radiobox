# Nightly turn audit has failed every night since deployment — `ffmpeg` is not installed on the Mac Studio

Status: ready-for-agent — one-line root cause, but the fix belongs in Studio
provisioning (`deploy/ansible/…/mac_studios`) and needs a `deploy-macstudio`
run, which is a human step. Land the provisioning change; a human deploys.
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
- Per the programme notes, a nightly success-rate metric in Loki
  (`job="radiobox-turn-audit"`) feeds a **<90% pivot tripwire**. A tripwire fed
  by a job that always exits 1 before emitting anything is not a tripwire.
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
