# The kitchen rig got quieter when the PCM baseline was fixed — recalibrate the A10 analog dial

Status: needs-triage — hoisted 2026-08-02 out of
`xvf3800-pcm-resets-on-usb-enum` so that directory could be archived. The fix
there is done and physically validated; this is the loudness consequence it
left behind, and it would have been buried.
Reported: 2026-07-12 (as a FOLLOW-UP line inside the XVF issue)
Reporter: mazda / claude (surfaced by the XVF PCM-baseline fix)

## What

The XVF3800 PCM-reset fix pinned the baseline at **42 steps = −18 dB**. Before
that fix, a bug in the pipewire container entrypoint had been setting
`amixer sset PCM 100%` (= 60 = 0 dB) on every engine start — so the rig had
been unintentionally running at **0 dB** for an unknown period.

Fixing the bug therefore made the kitchen audibly **quieter**, by roughly 18 dB
of digital attenuation. That is correct behaviour and the right baseline to
hold; the point is that the analog side was implicitly calibrated against the
wrong digital level.

## What to decide

The §D9 SPL recalibration: the A10's analog dial versus the now-correct digital
baseline. Concretely — is 42 the right baseline for the kitchen, or should the
role default (30) / kitchen host_var (42) move, with the analog dial adjusted to
match?

This is a perceptual judgement on the physical rig, so it is a human task and
cannot be settled from the code. It also interacts with
[[01-check-linear-mapping]], which asks whether the 0–10 → 0–100 mapping feels
right in the first place: both are "does the loudness curve feel correct in the
kitchen", and answering them in one session at the rig would be far cheaper than
two.

## Why it matters

Quieter-than-expected playback is exactly the kind of regression nobody files a
bug for — it reads as "the box is a bit quiet today" rather than as a change.
The 18 dB step happened in a fix nobody would connect to loudness.

## Where it lives

- `deploy/ansible/roles/xvf3800_init/` — `xvf3800_init_pcm_baseline` (role default 30)
- `deploy/ansible/inventory/host_vars/radiobox-pi*` — kitchen baseline 42, and
  `pipewire_xvf_pcm_level` (70%) derived from it
- §D9 — the unified volume-knob design decision

## Related

- [[01-check-linear-mapping]] — the sibling perceptual question; answer both at the rig
- [[../archive/xvf3800-pcm-resets-on-usb-enum]] — where this came from, and the
  full account of the two-writer bug that caused it
