import sys
import types
from pathlib import Path

import transcribe


def test_mlx_transcribe_pins_english(monkeypatch):
    calls = {}

    def fake_transcribe(path, **kwargs):
        calls["path"] = path
        calls.update(kwargs)
        return {"text": " hello "}

    monkeypatch.setitem(
        sys.modules, "mlx_whisper", types.SimpleNamespace(transcribe=fake_transcribe)
    )
    assert transcribe._mlx_transcribe("clip.wav") == "hello"
    assert calls["language"] == "en"


# spec: turn-audit/cache-hit-skips-transcription
def test_transcribe_clips_uses_cache_and_skips_transcribe_fn(tmp_path):
    cache_path = tmp_path / "cache.json"
    cache_path.write_text('{"a.wav": "cached text"}')
    calls = []

    def fake_transcribe(path: str) -> str:
        calls.append(path)
        return "should not be called"

    out = transcribe.transcribe_clips(
        [Path("a.wav")], cache_path=cache_path, transcribe_fn=fake_transcribe
    )
    assert out == {"a.wav": "cached text"}
    assert calls == []


def test_transcribe_clips_calls_fn_for_cache_misses_and_updates_cache(tmp_path):
    cache_path = tmp_path / "cache.json"
    cache_path.write_text('{"a.wav": "cached text"}')

    def fake_transcribe(path: str) -> str:
        return f"transcribed:{Path(path).name}"

    out = transcribe.transcribe_clips(
        [Path("a.wav"), Path("b.wav")],
        cache_path=cache_path,
        transcribe_fn=fake_transcribe,
    )
    assert out == {"a.wav": "cached text", "b.wav": "transcribed:b.wav"}

    reloaded = transcribe.load_cache(cache_path)
    assert reloaded["b.wav"] == "transcribed:b.wav"
    assert reloaded["a.wav"] == "cached text"


def test_transcribe_clips_without_cache_path_always_calls_fn(tmp_path):
    calls = []

    def fake_transcribe(path: str) -> str:
        calls.append(path)
        return "text"

    out = transcribe.transcribe_clips([Path("x.wav")], transcribe_fn=fake_transcribe)
    assert out == {"x.wav": "text"}
    assert calls == ["x.wav"]


def test_load_cache_missing_file_returns_empty(tmp_path):
    assert transcribe.load_cache(tmp_path / "nope.json") == {}


def test_load_cache_malformed_json_returns_empty(tmp_path):
    p = tmp_path / "bad.json"
    p.write_text("not json")
    assert transcribe.load_cache(p) == {}


def test_transcribe_clips_hears_window_1_only_for_a_tail_bearing_clip(tmp_path):
    """Ground truth (vad-bail, asr-divergence) must be of the audio the clip
    held before the 1500 ms tail existed: preroll + window 1."""
    import shutil
    import wave

    fixture = Path(__file__).parent / "fixtures" / "wake_clip_with_tail.wav"
    clip = tmp_path / "20261111T120000Z_911ce25a-5cbe-48e5-ad64-f5c6e0247371_c0.9000.wav"
    shutil.copy(fixture, clip)
    heard = {}

    def fake(path: str) -> str:
        with wave.open(path) as w:
            heard["n"] = w.getnframes()
        return "hello"

    out = transcribe.transcribe_clips([clip], transcribe_fn=fake)
    assert out == {clip.name: "hello"}
    assert heard["n"] == 320


def test_transcribe_clips_can_ask_for_the_tail(tmp_path):
    import shutil
    import wave

    fixture = Path(__file__).parent / "fixtures" / "wake_clip_with_tail.wav"
    clip = tmp_path / "c.wav"
    shutil.copy(fixture, clip)
    heard = {}

    def fake(path: str) -> str:
        with wave.open(path) as w:
            heard["n"] = w.getnframes()
        return ""

    transcribe.transcribe_clips([clip], transcribe_fn=fake, include_tail=True)
    assert heard["n"] == 640
