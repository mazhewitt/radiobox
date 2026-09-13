# Nightly automated turn audit — daily success rate + failure taxonomy

Status: DEPLOYED BUT STILL BROKEN IN PRODUCTION — root cause re-found 2026-09-13: `../turn-audit-nightly-ffmpeg-missing/README.md` (launchd login-shell PATH lacks `/opt/homebrew/bin`; fix landed, awaiting `make deploy-macstudio`). 30/30 nights failed 2026-08-14 → 2026-09-12. The week-unattended acceptance has still never started; backfill from 2026-07-24 once the deploy lands.

## Comments

- 2026-07-25 (scratch-loop, sonnet implementer + critic pass): implemented as
  OpenSpec change `openspec/changes/nightly-turn-audit/` (new `turn-audit`
  capability). Package `tools/turn_audit/` (uv, 59 pytest tests, wired into
  test-all.sh run_local): NAS clip pull (tar-over-ssh + .complete sentinel),
  mlx-whisper Python-API ground truth (global filename-keyed transcripts
  cache), Loki join handling both span formats (bare-JSON satellite +
  ANSI-prefixed orchestrator tracing lines), taxonomy classifier
  (non-command / success / vad-bail / asr-divergence / misroute /
  skill-error / tts-error; salvaged-but-misrouted stays misroute — recorded
  decision), NDJSON+markdown reports pushed to NAS
  (`/volume1/docker/radiobox-logs/turn-audit-reports/`), daily metrics line
  → Loki push (job="radiobox-turn-audit", counts only, no transcript text,
  loki_truncated flag). Ansible role `macstudio_turn_audit` (rsync with dev-
  artifact excludes, launchd co.radiobox.turn-audit nightly 06:30) as a
  second play in macstudio.yml — NOT yet deployed. **Backfill acceptance
  met**: 2026-07-24 run against real Loki + clip corpus reproduces the
  manual audit (auto 30 commands/12 failures/60% success vs manual 24/10/58%;
  all F1–F10 present with defensible buckets; deviations explained in the
  proposal; found+fixed 2 real classifier bugs: playback-control hyphen
  mismatch, F4 second-window recapture). Metrics line pushed with
  source="backfill" and query-back verified. Deploy-time check recorded:
  verify ssh-to-NAS from the LaunchDaemon context (no agent; needs
  passphrase-free key + resolvable HOME) via launchctl kickstart.

Triage 2026-07-24 decisions:
- **Runs on the Mac Studio** (always-on, on the NAS LAN, Apple silicon
  for mlx-whisper). One-time setup: mlx-whisper env + launchd job there.
- **Daily metrics → Loki synthetic stream → existing Grafana** (next to
  the wake-confidence dashboard); full reports (NDJSON + markdown, incl.
  transcripts) stay as dated files on the NAS per the privacy posture.

## Problem

The 2026-07-24 audit (58% command success) was manual: fetch clips from the
NAS, whisper-large ground truth, per-turn_id Loki join, hand-classify. The
system has no turn-success metric at all — reliability is currently
measured by user frustration. This issue automates the audit so the
marginal-gains programme (issues 01–05) is measurable, and so the pivot
tripwire in the README (plateau <90%) is a real number.

## Shape

Nightly job (runs on the laptop or Studio — needs LAN access to the NAS and
a whisper-large runtime; mlx-whisper on Apple silicon is fast, ~30 clips/day
in seconds):

1. Pull `date=<yesterday>` clips from
   `/volume1/docker/radiobox-logs/wake-clips/` (tar-over-ssh; scp is broken
   on the NAS).
2. Transcribe with large-v3 → ground-truth text per turn_id. (Use the
   mlx_whisper Python API, not the CLI — the `_c<conf>` filename suffix
   breaks the CLI's output naming.)
3. Join each turn_id against the span archive / Loki: prod ASR transcript
   line, route (`orch.recv` route_path/skill/via/outcome/ok), resolver
   action spans, tts.error spans, VAD attrs from `wake.capture*`.
4. Auto-classify each turn:
   - non-command (no follow-up, garbage ground truth, wake-phrase-only)
   - success (route ok, action span present, no tts.error)
   - failure, bucketed: vad-bail (vad_no_speech_bailed both windows +
     speech audible in ground truth), asr-divergence (ground truth ≠ prod
     transcript materially), misroute (skill mismatch vs ground-truth
     intent — heuristic or small LLM judge), skill-error
     (outcome=unknown_entity/validation/…), tts-error.
5. Emit a dated report (NDJSON + markdown summary) and push the daily
   success-rate + per-bucket counts somewhere visible — options: Loki
   synthetic stream → existing Grafana, or a flat file the Grafana
   dashboard reads. Alert (or at least a red line in the report) when the
   rate drops.

## Relationship to existing work

- `.scratch/wake-false-activation-reduction/02-clip-corpus-labelling-and-eval.md`
  wants the same clip↔span join for wake-model eval — share the join code,
  different consumer (that issue labels wakes; this one scores turns).
- `.scratch/corpus-replay-per-quant-ci-gating/` — the taxonomy output here
  is the natural regression corpus for that gating idea.
- Privacy: transcripts of household speech leave the NAS only as text in
  the report; keep reports on the NAS or laptop, per the corpus posture.

## Acceptance

- Backfill run over 2026-07-24 reproduces the manual audit within reason:
  ~24 commands, ~10 failures, same bucket assignment for the 10 (spot-check
  against `.scratch/archive/voice-turn-failures-2026-07-24/`).
- Runs unattended for a week; misses zero days; report accessible without
  ssh archaeology.

- 2026-07-25 (deploy): Studio deploy done via `make deploy-macstudio` (second
  play). Two provisioning landmines hit and fixed: (1) `uv` was not installed
  on the Studio — installed via Homebrew (0.11.32); (2) the predicted
  ssh-under-launchd landmine — the operator account's personal ssh key has a
  passphrase, which a LaunchDaemon cannot use (no agent). Provisioned a
  dedicated passphrase-free deploy key `~/.ssh/id_ed25519_turnaudit` on the
  Studio with a `Host aduki-nas.local 192.168.1.9` block in `~/.ssh/config`
  (IdentitiesOnly), authorized on the NAS; batch ssh verified. First
  kickstarted run then pulled all 30 clips of date=2026-07-24 successfully
  and was mid first-time mlx whisper-large-v3 model download when the loop
  closed — subsequent nightly runs (06:30) use the cached model. Remaining
  acceptance: runs unattended for a week, misses zero days.
