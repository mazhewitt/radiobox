# Wake false-activation reduction

43 % of "hey jarvis" activations are false (no human follow-up within 20 s),
~5.9/day at the production 0.72 confidence gate. The confidence dial cannot
fix this: true/false confidence distributions overlap almost completely
(AUC 0.639 over 26 days of span data, 2026-06-15 → 2026-07-11; false wakes
reach 0.97+). Full analysis in the 2026-07-11 session; key numbers repeated
in the issue files.

Two workstreams, ordered:

| # | File | What |
|---|------|------|
| 01 | [Detector config hardening](01-detector-config-hardening.md) | Free OpenWakeWord false-positive defences we currently leave off: patience, pre-trigger VAD gate, speex noise suppression |
| 02 | [Clip-corpus labelling + evaluation](02-clip-corpus-labelling-and-eval.md) | Use the new wake-clip corpus (commit 95c71ec) to auto-label true/false wakes and evaluate thresholds, verifiers, and alternative engines offline |
| 03 | [Custom verifier training](03-custom-verifier-training.md) | Train OpenWakeWord's per-environment second-stage verifier on the labelled corpus; shadow-mode rollout, retraining loop |

01 is shippable now with fixture tests. 02 unblocks ~2 weeks after the
corpus starts accumulating on the NAS (needs the wake-clips receiver built
there first — `deploy/nas/loki-grafana/README.md` §"Wake-clip corpus").

Related: `.scratch/openwakeword-late-fire-tuning/` (same detector, latency
angle — patience in 01 interacts with late-fire, see that issue before
tuning).
