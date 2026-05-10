## ADDED Requirements

### Requirement: Moonshine spike produces a defensible go/no-go report

The spike SHALL produce a markdown report at `/tmp/radiobox-baseline/moonshine-spike.md` that contains:

- A **per-file table** with columns: `file`, `expected_transcript`, `moonshine_transcript`, `wer_per_file`, `cold_ms`, `warm_p50_ms`, `regex_routes_correctly` (boolean).
- A **summary table** with: corpus size, aggregate WER, latency p50, latency p95, latency cold, count of regex misroutes.
- **Hardware + model fingerprint**: Mac Studio identifier, MLX/ONNX runtime version, Moonshine model variant + checksum, ONNX execution provider in use (e.g. `CoreMLExecutionProvider`).
- **Recommendation section** stating one of: (a) green-light Story A and proceed to write the `moonshine-asr-server` proposal; (b) pivot to `moonshine/base`; (c) pivot to whisper-MLX small.en; (d) fall back to candle-metal whisper-small.en — with a one-paragraph rationale citing the numbers.
- **Per-utterance failure analysis**: list of any files where WER > 25% or regex misrouted, with hypothesis about why (proper-noun handling, accent, background noise, out-of-vocabulary).

The decision criteria SHALL be applied as published in `design.md` decision D6 (p50 < 100 ms, WER < 10%, zero regex misroutes for closed-set utterances). The recommendation SHALL be unambiguous: either "build Story A" or "pivot to <named alternative>", not "looks promising".

#### Scenario: All criteria pass, recommendation is to build Story A

- **WHEN** the spike runs against the 54-WAV corpus on Mac Studio M1 Max
- **AND** measured warm p50 latency is below 100 ms
- **AND** aggregate WER is below 10%
- **AND** zero closed-set utterances misroute when the Moonshine transcript is fed to the regex pre-parser
- **THEN** the report's recommendation section says "Build Story A"
- **AND** identifies the chosen Moonshine variant (tiny vs base) for the production proposal
- **AND** lists any specific utterances that would need closer attention during Story A implementation (e.g. proper-noun stations, far-field robustness)

#### Scenario: Latency passes but WER fails on UK English

- **WHEN** warm p50 is below 100 ms but aggregate WER exceeds 10%
- **THEN** the report's recommendation section says "Pivot to whisper-MLX small.en"
- **AND** notes which utterance categories (live-radio names, programme titles, timer phrases) drove the WER up
- **AND** explicitly does NOT recommend stepping up to moonshine/base — accuracy gains from a bigger Moonshine variant are likely small and the latency budget tightens

#### Scenario: WER passes but latency fails

- **WHEN** WER is below 10% but warm p50 exceeds 100 ms on Mac Studio
- **THEN** the report's recommendation section says "Pivot to moonshine/base"
- **AND** notes the measured tiny latency so we have a baseline to compare base against
- **AND** flags that base may not be fast enough either, in which case the next pivot is whisper-MLX small.en

#### Scenario: Closed-set regex misroute even with low aggregate WER

- **WHEN** aggregate WER is below 10% but at least one canonical command ("stop", "pause", "resume", "play radio N") misroutes via the regex pre-parser
- **THEN** the report's recommendation section flags the misroute as a Story A blocker even if the headline numbers look good
- **AND** identifies the specific utterance pattern that broke
- **AND** suggests the smallest possible regex hardening (e.g. tolerate "Radio 4" vs "radio four") before pivoting models
