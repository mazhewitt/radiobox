"""Per-speaker voice-session replay (.scratch/family-voice-recognition-gap/01
A.2). Stages are stubbed; no openwakeword, verifier weights, ASR or real
audio. Each test pins one stage's failure to its own report column."""
from __future__ import annotations

import io
import subprocess
import sys
import types
import wave
from pathlib import Path

import pytest

import voice_session_replay as vsr
from wake_replay import FRAME_SAMPLES, SAMPLE_RATE

FPS = SAMPLE_RATE // FRAME_SAMPLES  # 12.5 -> 12 frames/s; use frame times


def frame_of(t_s: float) -> int:
    return int(t_s * SAMPLE_RATE) // FRAME_SAMPLES


def make_session(seconds: float, marks: dict[int, float]):
    """Synthetic session: frame i's samples all equal i (so stubs can tell
    which frame they see); `marks` = {frame_index: detector score}."""
    n = int(seconds * SAMPLE_RATE)
    samples = [(i // FRAME_SAMPLES) % 30000 for i in range(n)]

    def step(frame):
        idx = frame[0]
        return marks.get(idx, 0.0), ("window", idx)

    return samples, step


CUES_CSV = """start_s,end_s,speaker,expected
0.0,4.0,mum,hey jarvis play radio 4
4.0,8.0,kid,hey jarvis stop
8.0,12.0,kid,hey jarvis pause
"""


def cues():
    return vsr.read_cue_sheet(io.StringIO(CUES_CSV))


def test_cue_sheet_parses_rows():
    c = cues()
    assert [(x.speaker, x.start_s, x.end_s) for x in c] == [
        ("mum", 0.0, 4.0), ("kid", 4.0, 8.0), ("kid", 8.0, 12.0)]
    assert c[0].expected == "hey jarvis play radio 4"


def test_cue_sheet_rejects_overlapping_or_inverted_rows():
    with pytest.raises(ValueError):
        vsr.read_cue_sheet(io.StringIO("start_s,end_s,speaker,expected\n2,1,a,x\n"))
    with pytest.raises(ValueError):
        vsr.read_cue_sheet(io.StringIO(
            "start_s,end_s,speaker,expected\n0,3,a,x\n2,4,b,y\n"))


def run(marks, transcripts, verifier_scores=None, **kw):
    samples, step = make_session(12.0, marks)
    vs = verifier_scores or {}
    verify = (lambda w: vs.get(w[1], 1.0)) if verifier_scores is not None else None
    seen = []

    def transcribe(audio):
        seen.append(audio)
        # first sample identifies the frame the ASR slice starts on
        return transcripts.get(audio[0], "")

    rep = vsr.replay_session(samples, cues(), step, transcribe, verify_fn=verify,
                             detector_threshold=0.72, verifier_threshold=0.62, **kw)
    return rep, seen


def test_each_stage_failure_lands_in_its_own_column():
    f_mum, f_kid1, f_kid2 = frame_of(1.0), frame_of(5.0), frame_of(9.0)
    # mum: all good. kid cue 1: verifier rejects. kid cue 2: detector never fires.
    marks = {f_mum: 0.9, f_kid1: 0.8, f_kid2: 0.5}
    pre = 600 * SAMPLE_RATE // 1000
    start_mum = (f_mum + 1) * FRAME_SAMPLES - pre
    rep, seen = run(marks, {start_mum // FRAME_SAMPLES: "Hey Jarvis, play Radio four."},
                    verifier_scores={f_mum: 0.9, f_kid1: 0.3})
    by = rep.per_speaker
    assert by["mum"] == vsr.SpeakerRow(utterances=1, fired=1, accepted=1, window1=1, right=1)
    assert by["kid"] == vsr.SpeakerRow(utterances=2, fired=1, accepted=0, window1=0, right=0)
    assert len(seen) == 1  # rejected / unfired utterances never reach ASR


def test_wrong_transcript_only_costs_the_command_column():
    f = frame_of(1.0)
    pre = 600 * SAMPLE_RATE // 1000
    start = ((f + 1) * FRAME_SAMPLES - pre) // FRAME_SAMPLES
    rep, _ = run({f: 0.9}, {start: "hey jarvis play radio 3"}, verifier_scores={})
    assert rep.per_speaker["mum"] == vsr.SpeakerRow(
        utterances=1, fired=1, accepted=1, window1=1, right=0)


def test_asr_slice_starts_preroll_before_fire_and_runs_to_cue_end():
    f = frame_of(3.0)  # late enough that a 2 s preroll stays inside the cue
    _, seen = run({f: 0.9}, {}, verifier_scores=None)
    fire_end = (f + 1) * FRAME_SAMPLES
    pre = 600 * SAMPLE_RATE // 1000
    assert len(seen[0]) == 4 * SAMPLE_RATE - (fire_end - pre)
    _, seen2 = run({f: 0.9}, {}, verifier_scores=None, preroll_ms=2000)
    assert len(seen2[0]) == len(seen[0]) + (2000 - 600) * SAMPLE_RATE // 1000


def test_preroll_is_clamped_to_the_cue_start():
    f = frame_of(4.2)  # fire 0.2 s into kid's cue: preroll would cross into mum's
    _, seen = run({f: 0.9}, {}, verifier_scores=None)
    assert len(seen[0]) == 4 * SAMPLE_RATE


def test_verifier_off_accepts_every_fire():
    rep, _ = run({frame_of(5.0): 0.8}, {}, verifier_scores=None)
    assert rep.per_speaker["kid"].accepted == 1


def test_fire_outside_any_cue_is_counted_as_unattributed():
    samples, step = make_session(14.0, {frame_of(13.0): 0.9})
    rep = vsr.replay_session(samples, cues(), step, lambda a: "", verify_fn=None,
                             detector_threshold=0.72, verifier_threshold=0.62)
    assert rep.unattributed_fires == 1
    assert sum(r.fired for r in rep.per_speaker.values()) == 0


def test_sweep_recomputes_fired_and_accepted_from_cached_scores():
    marks = {frame_of(1.0): 0.6, frame_of(5.0): 0.8, frame_of(9.0): 0.9}
    calls = []
    samples, step = make_session(12.0, marks)

    def step_counting(frame):
        calls.append(1)
        return step(frame)

    vs = {frame_of(1.0): 0.5, frame_of(5.0): 0.7, frame_of(9.0): 0.4}
    rep = vsr.replay_session(samples, cues(), step_counting, lambda a: "",
                             verify_fn=lambda w: vs[w[1]],
                             detector_threshold=0.72, verifier_threshold=0.62,
                             detector_sweep=[0.5, 0.85], verifier_sweep=[0.3, 0.6])
    n_frames = len(samples) // FRAME_SAMPLES
    assert len(calls) == n_frames  # one streaming pass, sweep is from cache
    s = rep.sweep
    assert s[(0.5, 0.3)]["mum"] == (1, 1) and s[(0.5, 0.3)]["kid"] == (2, 2)
    assert s[(0.5, 0.6)]["mum"] == (1, 0) and s[(0.5, 0.6)]["kid"] == (2, 1)
    assert s[(0.85, 0.3)]["mum"] == (0, 0) and s[(0.85, 0.3)]["kid"] == (1, 1)


def test_sweep_uses_the_first_frame_at_the_swept_threshold():
    # Two candidate frames in one cue: low threshold fires earlier, and the
    # verifier must be scored on THAT window, not the later one.
    a, b = frame_of(0.5), frame_of(2.0)
    samples, step = make_session(12.0, {a: 0.6, b: 0.9})
    vs = {a: 0.1, b: 0.9}
    rep = vsr.replay_session(samples, cues(), step, lambda x: "",
                             verify_fn=lambda w: vs[w[1]],
                             detector_threshold=0.72, verifier_threshold=0.62,
                             detector_sweep=[0.5], verifier_sweep=[0.62])
    assert rep.sweep[(0.5, 0.62)]["mum"] == (1, 0)
    assert rep.per_speaker["mum"].accepted == 1


def sweep_report():
    marks = {frame_of(1.0): 0.6, frame_of(5.0): 0.8, frame_of(9.0): 0.9}
    samples, step = make_session(12.0, marks)
    vs = {frame_of(1.0): 0.5, frame_of(5.0): 0.7, frame_of(9.0): 0.4}
    return vsr.replay_session(samples, cues(), step, lambda a: "",
                              verify_fn=lambda w: vs[w[1]],
                              detector_threshold=0.72, verifier_threshold=0.62,
                              detector_sweep=[0.5, 0.85], verifier_sweep=[0.3, 0.6])


def test_render_mentions_every_speaker_and_sweep_point():
    text = vsr.render(sweep_report())
    assert "| speaker | utterances | detector fired | verifier accepted | " \
        "window 1 survived | command right | asr errors |" in text
    # per-speaker row: kid fired twice (0.8, 0.9 >= 0.72), verifier passes the
    # 0.7 one only; window 1 not replayed here, so its column says so.
    assert "| kid | 2 | 2 | 1 | n/a | 0 | 0 |" in text
    # sweep cells are fired/accepted, speakers in sorted order (kid, mum)
    assert "| detector | verifier | kid | mum |" in text
    assert "| 0.5 | 0.6 | 2/1 | 1/0 |" in text
    assert "| 0.85 | 0.3 | 1/1 | 0/0 |" in text


# --- window 1 (the post-fire VAD capture prod runs before dispatch) -------


def test_window1_bail_lands_in_its_own_column_and_never_reaches_asr():
    f_mum, f_kid = frame_of(1.0), frame_of(5.0)
    samples, step = make_session(12.0, {f_mum: 0.9, f_kid: 0.9})
    seen = []

    def window1(preroll, after):
        # kid's window 1 bails (no speech latched); mum's captures 1 s
        return None if preroll[-1] == f_kid else SAMPLE_RATE

    def transcribe(audio):
        seen.append(audio)
        return "hey jarvis play radio 4"

    rep = vsr.replay_session(samples, cues(), step, transcribe, verify_fn=None,
                             window1_fn=window1)
    assert rep.per_speaker["kid"] == vsr.SpeakerRow(
        utterances=2, fired=1, accepted=1, window1=0, right=0)
    assert rep.per_speaker["mum"] == vsr.SpeakerRow(
        utterances=1, fired=1, accepted=1, window1=1, right=1)
    assert len(seen) == 1


def test_window1_sees_the_preroll_and_the_audio_after_the_fire():
    f = frame_of(2.0)
    samples, step = make_session(12.0, {f: 0.9})
    got = {}

    def window1(preroll, after):
        got["preroll"], got["after"] = list(preroll), list(after)
        return 3 * FRAME_SAMPLES

    asr = []
    vsr.replay_session(samples, cues(), step, lambda a: asr.append(list(a)) or "",
                       verify_fn=None, window1_fn=window1)
    fire_end = (f + 1) * FRAME_SAMPLES
    pre = 600 * SAMPLE_RATE // 1000
    assert got["preroll"] == samples[fire_end - pre:fire_end]
    # window 1 listens from the fire to the end of the cue (4.0 s)
    assert got["after"] == samples[fire_end:4 * SAMPLE_RATE]
    # prod dispatches preroll + window 1's capture, not the rest of the cue
    assert asr == [samples[fire_end - pre:fire_end + 3 * FRAME_SAMPLES]]


# --- ASR failures are not recognition misses ------------------------------


def test_asr_error_is_counted_apart_from_command_right():
    f_mum = frame_of(1.0)
    samples, step = make_session(12.0, {f_mum: 0.9, frame_of(5.0): 0.9})

    def transcribe(audio):
        if audio[-1] >= frame_of(4.0):
            raise vsr.AsrError("timeout(30000ms)")
        return "hey jarvis play radio 4"

    rep = vsr.replay_session(samples, cues(), step, transcribe, verify_fn=None)
    assert rep.per_speaker["kid"] == vsr.SpeakerRow(
        utterances=2, fired=1, accepted=1, window1=1, right=0, asr_errors=1)
    assert rep.per_speaker["mum"].asr_errors == 0
    kid = [u for u in rep.utterances if u["speaker"] == "kid" and u["fire_frame"]]
    assert kid[0]["asr_error"] == "timeout(30000ms)" and kid[0]["transcript"] is None


EVAL_ASR_HEADER = ("file,expected,actual,server_dur_ms,wall_dur_ms,"
                   "verbatim_match,normalized_match,error\n")


def eval_asr_transcriber(tmp_path, run):
    return vsr._eval_asr_transcriber(Path("eval-asr"), "http://asr", 30000, tmp_path,
                                     run=run)


def test_eval_asr_transcriber_returns_the_transcript_and_bounds_the_process(tmp_path):
    calls = []

    def run(cmd, **kw):
        calls.append(kw)
        return subprocess.CompletedProcess(
            cmd, 0, EVAL_ASR_HEADER + "utt-0001.wav,-,Hey Jarvis stop,400,410,false,false,\n", "")

    assert eval_asr_transcriber(tmp_path, run)([0] * 100) == "Hey Jarvis stop"
    # eval-asr makes a warm-up call plus the recorded one, each bounded by
    # --timeout-ms; the process as a whole must be bounded too.
    assert 60 <= calls[0]["timeout"] <= 120


def test_eval_asr_per_entry_error_raises_asr_error_not_an_empty_transcript(tmp_path):
    def run(cmd, **kw):
        return subprocess.CompletedProcess(
            cmd, 1, EVAL_ASR_HEADER + "utt-0001.wav,-,,,30001,false,false,timeout(30000ms)\n", "")

    with pytest.raises(vsr.AsrError, match="timeout"):
        eval_asr_transcriber(tmp_path, run)([0] * 100)


def test_eval_asr_hung_process_is_a_stage_failure(tmp_path):
    def run(cmd, **kw):
        raise subprocess.TimeoutExpired(cmd, kw["timeout"], stderr=b"connecting...")

    with pytest.raises(RuntimeError, match="timed out"):
        eval_asr_transcriber(tmp_path, run)([0] * 100)


# --- the real window-1 stage drives satellite's own code ------------------


class ScriptedVad:
    """Stands in for Silero only: probability 0.4 on any non-silent chunk --
    above prod's window-1 onset bar (0.35) but below the shared 0.5."""

    def __init__(self):
        self.calls = 0

    def process_array(self, chunk):
        self.calls += 1
        return 0.4 if float(abs(chunk).max()) > 0.01 else 0.0

    def reset(self):
        pass


@pytest.fixture
def satellite_without_audio_deps(monkeypatch):
    """Import satellite's real vad_capture / turn_policy / config with the
    two native deps (Silero ONNX, PortAudio) stubbed at the module level;
    the VAD itself is injected."""
    for name in ("pysilero_vad", "sounddevice"):
        mod = types.ModuleType(name)
        mod.SileroVoiceActivityDetector = ScriptedVad
        monkeypatch.setitem(sys.modules, name, mod)
    for name in ("capture", "vad_capture", "turn_policy", "config"):
        monkeypatch.delitem(sys.modules, name, raising=False)
    yield
    for name in ("capture", "vad_capture", "turn_policy", "config"):
        sys.modules.pop(name, None)


def test_real_window1_applies_prods_onset_gate(satellite_without_audio_deps):
    window1 = vsr._real_window1_fn(vad_factory=ScriptedVad)
    pre = [0] * (600 * SAMPLE_RATE // 1000)  # silent preroll: no boundary relax
    voice = [8000] * SAMPLE_RATE + [0] * SAMPLE_RATE  # 1 s quiet voice, 1 s silence
    n = window1(pre, voice)
    # 0.4 clears the 0.35 onset bar, so window 1 latches; the tail is judged
    # at 0.5, so the voice reads as silence after the latch and endpoints on
    # the 300 ms tail -- well before the 2 s of audio runs out.
    assert n is not None and 0 < n < SAMPLE_RATE
    assert window1(pre, [0] * (2 * SAMPLE_RATE)) is None  # silence: bails
    # 160 ms of voice (5 VAD chunks) clears the 128 ms onset min-speech but
    # not the 200 ms the later windows use.
    burst = [8000] * (5 * 512) + [0] * SAMPLE_RATE
    assert window1(pre, burst) is not None


def test_real_window1_loads_satellite_modules_not_turn_audit_namesakes(
        satellite_without_audio_deps):
    vsr._real_window1_fn(vad_factory=ScriptedVad)
    assert "satellite" in Path(sys.modules["vad_capture"].__file__).parts
    with pytest.raises(ImportError, match="satellite"):
        vsr._sat_import("asr_eval_score")  # turn_audit module, not satellite's


def test_read_wav_mono_and_rejects_wrong_rate():
    buf = io.BytesIO()
    with wave.open(buf, "wb") as w:
        w.setnchannels(2); w.setsampwidth(2); w.setframerate(SAMPLE_RATE)
        w.writeframes(b"\x01\x00\x02\x00" * 10)
    assert vsr.read_wav(io.BytesIO(buf.getvalue()), channel=0) == [1] * 10
    assert vsr.read_wav(io.BytesIO(buf.getvalue()), channel=1) == [2] * 10
    bad = io.BytesIO()
    with wave.open(bad, "wb") as w:
        w.setnchannels(1); w.setsampwidth(2); w.setframerate(48000)
        w.writeframes(b"\x00\x00")
    with pytest.raises(ValueError):
        vsr.read_wav(io.BytesIO(bad.getvalue()))
