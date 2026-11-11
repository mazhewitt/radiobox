"""Per-speaker replay of a recorded voice session through the prod wake
pipeline (.scratch/family-voice-recognition-gap/01, Plan A item 2).

A session WAV is streamed ONCE through the detector in prod-sized frames
(continuously, like the live loop, so there is no per-utterance cold
buffer). A cue sheet (start_s, end_s, speaker, expected) segments it. For
each cue the report says, per speaker:

  utterances -> detector fired -> verifier accepted -> window 1 survived
             -> command right   (+ asr errors, kept out of command right)

Each column only counts utterances that passed the previous one, so a loss
is attributed to the first stage that dropped it. Per-frame detector scores
and the fire window's verifier score are cached, so the detector/verifier
threshold sweep needs no second pass over the audio.

Prod-pipeline fidelity, stated rather than approximated:
  * the fire gate is `wake_replay.fires` (KEEP IN SYNC with detect_loop);
  * the detector VAD (0.5 in prod) is the real oww Model's `vad_threshold`,
    built by the CLI's real stage -- not modelled here;
  * the verifier is satellite/src/wake_verifier.py's own scorer (CLI);
  * window 1 is satellite's own code (CLI: `_real_window1_fn`): the preroll
    boundary probe, preroll priming, turn_policy.window1_min_speech_ms and
    vad_capture.vad_endpointed_capture with the onset gate, at satellite
    config's defaults. The only glue repeated from wake_turn.handle_wake_turn
    is the parameter selection that is not a function there (onset
    threshold off when the boundary relaxed the gate). It listens from the
    fire to the cue end; a bail ends the utterance at that column (prod's
    late-boop second window is not replayed). Without a window-1 stage the
    column reads n/a and ASR gets everything to the cue end;
  * the ASR input is `preroll_ms` before the end of the firing frame
    (clamped to the cue start) plus window 1's capture, as prod dispatches.
    An ASR failure (timeout, server error) is an `asr errors` count, never
    a wrong command;
  * the detector is not reset after a fire (prod hands off to the turn).

Pure: every stage is injected, so tests never load openwakeword, weights,
or an ASR server. `main` wires the real stages.
"""
from __future__ import annotations

import argparse
import csv
import json
import subprocess
import sys
import tempfile
import wave
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable, Iterable, Sequence, TextIO

from asr_eval_score import command
from wake_replay import FRAME_SAMPLES, SAMPLE_RATE, fires

StepFn = Callable[[Sequence[int]], "tuple[float, Any]"]
VerifyFn = Callable[[Any], float]
TranscribeFn = Callable[[Sequence[int]], str]
# (preroll, audio after the fire) -> samples window 1 captured, None = bailed
Window1Fn = Callable[[Sequence[int], Sequence[int]], "int | None"]

PROD_DETECTOR_THRESHOLD = 0.72
PROD_VERIFIER_THRESHOLD = 0.62
PROD_PREROLL_MS = 600


class AsrError(RuntimeError):
    """One utterance's transcription failed (timeout, server error). Counted
    per speaker apart from `command right`; any other exception aborts."""


@dataclass(frozen=True)
class Cue:
    start_s: float
    end_s: float
    speaker: str
    expected: str


@dataclass(frozen=True)
class SpeakerRow:
    utterances: int = 0
    fired: int = 0
    accepted: int = 0
    window1: int = 0
    right: int = 0
    asr_errors: int = 0


@dataclass
class SessionReport:
    per_speaker: dict[str, SpeakerRow]
    sweep: dict[tuple[float, float], dict[str, tuple[int, int]]]
    unattributed_fires: int
    detector_threshold: float
    verifier_threshold: float | None
    window1_replayed: bool = False
    utterances: list[dict] = field(default_factory=list)


def read_cue_sheet(f: TextIO) -> list[Cue]:
    out: list[Cue] = []
    for row in csv.DictReader(f):
        cue = Cue(float(row["start_s"]), float(row["end_s"]),
                  row["speaker"].strip(), row["expected"].strip())
        if cue.end_s <= cue.start_s:
            raise ValueError(f"cue ends before it starts: {row}")
        out.append(cue)
    out.sort(key=lambda c: c.start_s)
    for a, b in zip(out, out[1:]):
        if b.start_s < a.end_s:
            raise ValueError(f"cues overlap: {a} / {b}")
    return out


def read_wav(f, *, channel: int = 0) -> list[int]:
    """16 kHz s16 WAV -> one channel's samples (the channel the detector
    hears; pick it to match what the recording captured)."""
    import array

    with wave.open(f, "rb") as w:
        if w.getframerate() != SAMPLE_RATE or w.getsampwidth() != 2:
            raise ValueError(f"need {SAMPLE_RATE} Hz s16, got "
                             f"{w.getframerate()} Hz x{w.getsampwidth() * 8} bit")
        ch = w.getnchannels()
        data = array.array("h", w.readframes(w.getnframes()))
    if sys.byteorder == "big":
        data.byteswap()
    return list(data[channel::ch])


def _cue_frames(cue: Cue, n_frames: int) -> range:
    """Frames whose START lies inside the cue."""
    lo = -(-int(cue.start_s * SAMPLE_RATE) // FRAME_SAMPLES)
    hi = -(-int(cue.end_s * SAMPLE_RATE) // FRAME_SAMPLES)
    return range(lo, min(hi, n_frames))


def _first_fire(scores: list[float], frames: range, t: float, patience: int) -> int | None:
    i = fires((scores[f] for f in frames), confidence=t, patience=patience)
    return None if i is None else frames[i]


def replay_session(
    samples: Sequence[int],
    cues: Sequence[Cue],
    step_fn: StepFn,
    transcribe_fn: TranscribeFn,
    *,
    verify_fn: VerifyFn | None,
    window1_fn: Window1Fn | None = None,
    detector_threshold: float = PROD_DETECTOR_THRESHOLD,
    verifier_threshold: float = PROD_VERIFIER_THRESHOLD,
    patience: int = 0,
    preroll_ms: int = PROD_PREROLL_MS,
    detector_sweep: Iterable[float] = (),
    verifier_sweep: Iterable[float] = (),
) -> SessionReport:
    n_frames = len(samples) // FRAME_SAMPLES
    cue_ranges = [_cue_frames(c, n_frames) for c in cues]
    in_cue = {f for r in cue_ranges for f in r}

    scores: list[float] = []
    windows: dict[int, Any] = {}
    for f in range(n_frames):
        s, w = step_fn(samples[f * FRAME_SAMPLES : (f + 1) * FRAME_SAMPLES])
        scores.append(float(s))
        if f in in_cue:
            windows[f] = w

    vcache: dict[int, float] = {}

    def vscore(f: int) -> float | None:
        if verify_fn is None:
            return None
        if f not in vcache:
            vcache[f] = float(verify_fn(windows[f]))
        return vcache[f]

    def accepted(f: int, vt: float) -> bool:
        v = vscore(f)
        return v is None or v >= vt

    rows: dict[str, SpeakerRow] = {}
    detail: list[dict] = []
    pre = preroll_ms * SAMPLE_RATE // 1000
    for cue, frames in zip(cues, cue_ranges):
        f = _first_fire(scores, frames, detector_threshold, patience)
        ok_v = f is not None and accepted(f, verifier_threshold)
        ok_w1, hyp, right, asr_error = False, None, False, None
        if ok_v:
            cue_lo = int(cue.start_s * SAMPLE_RATE)
            cue_hi = min(int(cue.end_s * SAMPLE_RATE), len(samples))
            fire_end = (f + 1) * FRAME_SAMPLES
            start = max(cue_lo, fire_end - pre)
            end: int | None = cue_hi
            if window1_fn is not None:
                n = window1_fn(samples[start:fire_end], samples[fire_end:cue_hi])
                end = None if n is None else min(fire_end + n, cue_hi)
            ok_w1 = end is not None
            if ok_w1:
                try:
                    hyp = transcribe_fn(samples[start:end])
                except AsrError as err:
                    asr_error = str(err)
                else:
                    right = command(hyp) == command(cue.expected)
        r = rows.get(cue.speaker, SpeakerRow())
        rows[cue.speaker] = SpeakerRow(
            r.utterances + 1, r.fired + (f is not None), r.accepted + ok_v,
            r.window1 + ok_w1, r.right + right, r.asr_errors + (asr_error is not None))
        detail.append({"speaker": cue.speaker, "start_s": cue.start_s,
                       "expected": cue.expected, "fire_frame": f,
                       "peak": max((scores[x] for x in frames), default=0.0),
                       "verifier_score": None if f is None else vscore(f),
                       "window1_survived": ok_w1, "transcript": hyp,
                       "asr_error": asr_error, "right": right})

    sweep: dict[tuple[float, float], dict[str, tuple[int, int]]] = {}
    vts = list(verifier_sweep)
    for dt in detector_sweep:
        for vt in vts:
            point: dict[str, tuple[int, int]] = {}
            for cue, frames in zip(cues, cue_ranges):
                f = _first_fire(scores, frames, dt, patience)
                n_f, n_a = point.get(cue.speaker, (0, 0))
                point[cue.speaker] = (n_f + (f is not None),
                                      n_a + (f is not None and accepted(f, vt)))
            sweep[(dt, vt)] = point

    # Fires in the gaps between cues (chatter, music): false-wake pressure.
    unattributed = 0
    run_: list[int] = []
    for f in range(n_frames + 1):
        if f < n_frames and f not in in_cue:
            run_.append(f)
            continue
        if run_ and fires((scores[x] for x in run_), confidence=detector_threshold,
                          patience=patience) is not None:
            unattributed += 1
        run_ = []

    return SessionReport(rows, sweep, unattributed, detector_threshold,
                         verifier_threshold if verify_fn else None,
                         window1_fn is not None, detail)


def render(rep: SessionReport) -> str:
    vt = "off" if rep.verifier_threshold is None else f"{rep.verifier_threshold:g}"
    w1 = "replayed" if rep.window1_replayed else "off"
    lines = [f"detector >= {rep.detector_threshold:g}, verifier >= {vt}, window 1 {w1}", "",
             "| speaker | utterances | detector fired | verifier accepted | "
             "window 1 survived | command right | asr errors |",
             "|---|---|---|---|---|---|---|"]
    for name, r in sorted(rep.per_speaker.items()):
        w = r.window1 if rep.window1_replayed else "n/a"
        lines.append(f"| {name} | {r.utterances} | {r.fired} | {r.accepted} | {w} "
                     f"| {r.right} | {r.asr_errors} |")
    lines.append(f"\nfires outside any cue: {rep.unattributed_fires}")
    if rep.sweep:
        speakers = sorted(rep.per_speaker)
        lines += ["", "sweep (fired/verifier accepted per speaker):", "",
                  "| detector | verifier | " + " | ".join(speakers) + " |",
                  "|---|---|" + "---|" * len(speakers)]
        for (dt, v), point in sorted(rep.sweep.items()):
            cells = [f"{point.get(s, (0, 0))[0]}/{point.get(s, (0, 0))[1]}" for s in speakers]
            lines.append(f"| {dt:g} | {v:g} | " + " | ".join(cells) + " |")
    return "\n".join(lines) + "\n"


# --- real stages (not unit-tested: need openwakeword, weights, ASR) -------

_REPO = Path(__file__).resolve().parents[3]
_SAT_SRC = _REPO / "satellite" / "src"


def _sat_import(name: str):
    """Import a satellite/src module. turn_audit has namesakes (wake_verifier),
    so refuse anything that did not come from satellite/src."""
    import importlib

    sys.path.insert(0, str(_SAT_SRC))
    try:
        mod = importlib.import_module(name)
    finally:
        sys.path.remove(str(_SAT_SRC))
    where = Path(getattr(mod, "__file__", "") or "").resolve()
    if _SAT_SRC.resolve() not in where.parents:
        raise ImportError(f"{name} resolved to {where}, not satellite/src")
    return mod


def _real_step_fn(model_name: str, vad_threshold: float):
    """oww Model built the way satellite detect_loop builds it, windowed by
    satellite wake_verifier.window_of (imported, not copied)."""
    import numpy as np
    from openwakeword.model import Model

    sat_verifier = _sat_import("wake_verifier")

    kw: dict = {"wakeword_models": [model_name]}
    if vad_threshold > 0:
        kw["vad_threshold"] = vad_threshold
    model = Model(**kw)

    def step(frame):
        preds = model.predict(np.asarray(frame, dtype=np.int16))
        return max(preds.values(), default=0.0), sat_verifier.window_of(model)

    return step, sat_verifier


def _real_window1_fn(vad_factory=None) -> Window1Fn:
    """Window 1 exactly as wake_turn.handle_wake_turn runs it in alsa mode,
    at satellite config's defaults, through satellite's own functions. Needs
    the satellite environment (Silero via pysilero_vad)."""
    import numpy as np

    vad_capture = _sat_import("vad_capture")
    turn_policy = _sat_import("turn_policy")
    sc = _sat_import("config")
    frame = FRAME_SAMPLES

    def warm():  # as detect_loop.run_loop builds both instances
        v = (vad_factory or vad_capture.SileroVoiceActivityDetector)()
        v.process_array(np.zeros(vad_capture.capture.VAD_CHUNK_SAMPLES, dtype=np.float32))
        v.reset()
        return v

    vad, probe = warm(), warm()
    max_frames = max(1, (sc.DEFAULT_CAPTURE_MS * SAMPLE_RATE) // (frame * 1000))

    def window1(preroll: Sequence[int], after: Sequence[int]) -> int | None:
        pre = np.asarray(preroll, dtype=np.int16)
        boundary = vad_capture.preroll_tail_has_speech(
            pre, threshold=sc.DEFAULT_VAD_THRESHOLD,
            boundary_ms=sc.DEFAULT_VAD_PREROLL_BOUNDARY_MS, probe_vad=probe)
        vad_capture.prime_vad_with_preroll(vad, pre)  # vad_prime_from_preroll=True
        min_speech = turn_policy.window1_min_speech_ms(
            input_mode="alsa", preroll_boundary_speech=boundary,
            vad_min_speech_ms=sc.DEFAULT_VAD_ONSET_MIN_SPEECH_MS)
        frames = (np.asarray(after[i:i + frame], dtype=np.int16)
                  for i in range(0, len(after) - frame + 1, frame))
        captured, seen, _, bailed, _ = vad_capture.vad_endpointed_capture(
            frames, vad, max_frames=max_frames, tail_ms=sc.DEFAULT_VAD_TAIL_MS,
            no_speech_ms=sc.DEFAULT_VAD_NO_SPEECH_MS, threshold=sc.DEFAULT_VAD_THRESHOLD,
            min_speech_ms=min_speech,
            # wake_turn: the onset bar rides with the onset min-speech gate
            onset_threshold=None if boundary else sc.DEFAULT_VAD_ONSET_THRESHOLD)
        vad.reset()  # as wake_turn does after every window 1
        if not seen or bailed:
            return None
        return sum(len(c) for c in captured)

    return window1


def _eval_asr_transcriber(eval_asr: Path, server: str, timeout_ms: int, tmp: Path,
                          *, run=subprocess.run):
    """Same path as `radiobox-asr-eval run`: the Rust eval-asr harness against
    a radiobox-asr-server (start that with large-v3 + the prod prompt)."""
    n = [0]
    # eval-asr makes a warm-up call and the recorded one, each bounded by
    # --timeout-ms; the margin covers process start and connect.
    proc_timeout_s = 2 * timeout_ms / 1000 + 30

    def transcribe(audio: Sequence[int]) -> str:
        import array

        n[0] += 1
        wav = tmp / f"utt-{n[0]:04d}.wav"
        with wave.open(str(wav), "wb") as w:
            w.setnchannels(1); w.setsampwidth(2); w.setframerate(SAMPLE_RATE)
            w.writeframes(array.array("h", audio).tobytes())
        manifest = tmp / "one.toml"
        manifest.write_text(f'[[entry]]\nfile = "{wav}"\ntranscript = "-"\n')
        try:
            proc = run([str(eval_asr), "--manifest", str(manifest), "--server",
                        server, "--timeout-ms", str(timeout_ms)],
                       capture_output=True, text=True, timeout=proc_timeout_s)
        except subprocess.TimeoutExpired as err:
            tail = err.stderr if isinstance(err.stderr, str) else (err.stderr or b"").decode(
                errors="replace")
            raise RuntimeError(f"eval-asr timed out after {proc_timeout_s:g} s: "
                               f"{tail[-500:]}") from err
        rows = list(csv.DictReader(proc.stdout.splitlines()))
        if proc.returncode not in (0, 1) or not rows:  # 1 = harness gate FAIL, has rows
            raise RuntimeError(f"eval-asr failed rc={proc.returncode}: {proc.stderr[-500:]}")
        if rows[0]["error"]:
            raise AsrError(rows[0]["error"])
        return rows[0]["actual"]

    return transcribe


def _floats(s: str) -> list[float]:
    return [float(x) for x in s.split(",") if x.strip()]


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(prog="radiobox-voice-replay", description=__doc__.split("\n")[0])
    p.add_argument("--wav", type=Path, required=True)
    p.add_argument("--cues", type=Path, required=True, help="CSV start_s,end_s,speaker,expected")
    p.add_argument("--channel", type=int, default=0)
    p.add_argument("--model-name", default="hey_jarvis")
    p.add_argument("--detector-vad", type=float, default=0.5)
    p.add_argument("--detector-threshold", type=float, default=PROD_DETECTOR_THRESHOLD)
    p.add_argument("--patience", type=int, default=0)
    p.add_argument("--verifier", default="", help="weights .npz (empty = verifier off)")
    p.add_argument("--verifier-threshold", type=float, default=PROD_VERIFIER_THRESHOLD)
    p.add_argument("--preroll-ms", type=int, default=PROD_PREROLL_MS)
    p.add_argument("--no-window1", action="store_true",
                   help="skip window 1 (ASR then gets the preroll to the cue end)")
    p.add_argument("--server", required=True, help="radiobox-asr-server URL (large-v3 + prompt)")
    p.add_argument("--eval-asr", type=Path, default=_REPO / "target/release/eval-asr")
    p.add_argument("--timeout-ms", type=int, default=30000)
    p.add_argument("--detector-sweep", type=_floats, default=[])
    p.add_argument("--verifier-sweep", type=_floats, default=[])
    p.add_argument("--json", type=Path, help="write per-utterance detail here")
    a = p.parse_args(argv)

    with a.cues.open() as f:
        cues = read_cue_sheet(f)
    samples = read_wav(str(a.wav), channel=a.channel)
    step, sat_verifier = _real_step_fn(a.model_name, a.detector_vad)
    v = sat_verifier.load(a.verifier)
    if a.verifier and v is None:
        raise SystemExit(f"cannot load verifier {a.verifier}")
    with tempfile.TemporaryDirectory() as tmp:
        rep = replay_session(
            samples, cues, step,
            _eval_asr_transcriber(a.eval_asr, a.server, a.timeout_ms, Path(tmp)),
            verify_fn=v.score if v else None,
            window1_fn=None if a.no_window1 else _real_window1_fn(),
            detector_threshold=a.detector_threshold,
            verifier_threshold=a.verifier_threshold, patience=a.patience,
            preroll_ms=a.preroll_ms, detector_sweep=a.detector_sweep,
            verifier_sweep=a.verifier_sweep or ([a.verifier_threshold] if a.detector_sweep else []))
    print(render(rep), end="")
    if a.json:
        a.json.write_text(json.dumps(rep.utterances, indent=1))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
