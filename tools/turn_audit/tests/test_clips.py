from pathlib import Path

import clips


def test_parse_clip_filename():
    p = Path("20260724T175646Z_911ce25a-5cbe-48e5-ad64-f5c6e0247371_c0.9868.wav")
    info = clips.parse_clip_filename(p)
    assert info is not None
    assert info.turn_id == "911ce25a-5cbe-48e5-ad64-f5c6e0247371"
    assert info.ts == "20260724T175646Z"
    assert info.confidence == 0.9868


def test_parse_clip_filename_rejects_non_matching():
    assert clips.parse_clip_filename(Path("transcripts.json")) is None
    assert clips.parse_clip_filename(Path("not_a_clip.wav")) is None


def test_list_clips_sorted_and_filters_non_matching(tmp_path):
    day_dir = tmp_path / "date=2026-07-24"
    day_dir.mkdir()
    (day_dir / "20260724T175804Z_4daae538-e9ab-4f2d-a7fc-972983513ebf_c0.8559.wav").write_bytes(b"")
    (day_dir / "20260724T175646Z_911ce25a-5cbe-48e5-ad64-f5c6e0247371_c0.9868.wav").write_bytes(b"")
    (day_dir / "eval-manifest.toml").write_text("")
    result = clips.list_clips(day_dir)
    assert [c.ts for c in result] == ["20260724T175646Z", "20260724T175804Z"]


def test_list_clips_missing_dir_returns_empty(tmp_path):
    assert clips.list_clips(tmp_path / "does-not-exist") == []


def test_pull_day_clips_skips_pull_when_sentinel_present(tmp_path, monkeypatch):
    dest = tmp_path / "date=2026-07-24"
    dest.mkdir()
    (dest / clips.PULL_COMPLETE_SENTINEL).touch()

    calls = []
    monkeypatch.setattr(
        clips.nas_transport, "pull_dir",
        lambda **kw: calls.append(kw),
    )

    result = clips.pull_day_clips(date="2026-07-24", local_root=tmp_path)
    assert result == dest
    assert calls == []  # no pull attempted -- sentinel says it's already complete


# spec: turn-audit/a-partial-prior-pull-is-retried-not-trusted
def test_pull_day_clips_repulls_partial_extraction_missing_sentinel(tmp_path, monkeypatch):
    # A directory with *.wav files but no sentinel represents a partial
    # pull (network drop mid-tar-stream, killed process) -- it must NOT
    # be trusted as complete just because some clips exist.
    dest = tmp_path / "date=2026-07-24"
    dest.mkdir()
    (dest / "20260724T175646Z_911ce25a-5cbe-48e5-ad64-f5c6e0247371_c0.9868.wav").write_bytes(b"")

    calls = []

    def fake_pull_dir(**kw):
        calls.append(kw)

    monkeypatch.setattr(clips.nas_transport, "pull_dir", fake_pull_dir)

    result = clips.pull_day_clips(date="2026-07-24", local_root=tmp_path)
    assert result == dest
    assert len(calls) == 1  # pull WAS attempted despite existing *.wav files
    assert (dest / clips.PULL_COMPLETE_SENTINEL).is_file()  # sentinel written after success


def test_pull_day_clips_writes_sentinel_after_successful_pull(tmp_path, monkeypatch):
    dest = tmp_path / "date=2026-07-24"

    def fake_pull_dir(**kw):
        # Simulate what a real pull does: create the dest dir with clips.
        dest.mkdir(parents=True, exist_ok=True)
        (dest / "20260724T175646Z_911ce25a-5cbe-48e5-ad64-f5c6e0247371_c0.9868.wav").write_bytes(b"")

    monkeypatch.setattr(clips.nas_transport, "pull_dir", fake_pull_dir)

    clips.pull_day_clips(date="2026-07-24", local_root=tmp_path)
    assert (dest / clips.PULL_COMPLETE_SENTINEL).is_file()


# ---- tail-bearing clips (.scratch/satellite-post-wake-endpointing/01) ------
#
# Since that change the satellite saves preroll + window 1 + a 1500 ms tail
# and records window1_end_samples in a RIFF LIST/INFO ICMT comment. The
# fixture is written by satellite/src/wake_clips.py (pinned byte-for-byte by
# satellite/tests/test_wake_clips.py): 160 samples preroll (1), 160 window 1
# (2), 320 tail (3).

import io
import wave

TAIL_CLIP = Path(__file__).parent / "fixtures" / "wake_clip_with_tail.wav"


def _samples(wav_bytes: bytes) -> list[int]:
    with wave.open(io.BytesIO(wav_bytes)) as w:
        raw = w.readframes(w.getnframes())
    return [int.from_bytes(raw[i : i + 2], "little", signed=True) for i in range(0, len(raw), 2)]


def _plain_wav(n: int) -> bytes:
    buf = io.BytesIO()
    with wave.open(buf, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(16000)
        w.writeframes(b"\x01\x00" * n)
    return buf.getvalue()


def test_window1_end_samples_read_from_the_satellite_clip():
    assert clips.window1_end_samples(TAIL_CLIP.read_bytes()) == 320


def test_window1_end_samples_none_for_a_pre_tail_clip():
    assert clips.window1_end_samples(_plain_wav(100)) is None


def test_window1_wav_cuts_the_tail_off():
    cut = clips.window1_wav(TAIL_CLIP.read_bytes())
    assert _samples(cut) == [1] * 160 + [2] * 160


def test_window1_wav_leaves_a_pre_tail_clip_untouched():
    src = _plain_wav(100)
    assert clips.window1_wav(src) == src
