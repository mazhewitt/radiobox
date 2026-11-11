"""Tests for wake_clips: the wake-clip spool + NAS uploader.

Every wake detection saves a WAV (preroll + first capture window) to a local
spool directory; a background uploader PUTs each clip to the NAS receiver and
deletes it on success. The spool is bounded so a NAS outage can never fill the
Pi's SD card. Clips are the labelled corpus for wake-model evaluation (the
20s-follow-up heuristic labels them via turn_id join against the span archive).
"""
import threading
import wave
from pathlib import Path

import numpy as np
import pytest

import wake_clips
from wake_clips import ClipSpool


SAMPLE_RATE = 16000


def _samples(ms: int, value: int = 1000) -> np.ndarray:
    return np.full(SAMPLE_RATE * ms // 1000, value, dtype=np.int16)


def _spool(tmp_path: Path, **kwargs) -> ClipSpool:
    kwargs.setdefault("max_spool_bytes", 10 * 1024 * 1024)
    return ClipSpool(spool_dir=tmp_path / "clips", **kwargs)


class TestSaveClip:
    def test_writes_wav_with_preroll_then_capture(self, tmp_path):
        spool = _spool(tmp_path)
        path = spool.save(
            preroll=_samples(100, 111),
            captured=[_samples(50, 222), _samples(50, 333)],
            turn_id="abcd-1234",
            confidence=0.8123,
        )
        assert path is not None and path.exists()
        with wave.open(str(path), "rb") as wf:
            assert wf.getnchannels() == 1
            assert wf.getsampwidth() == 2
            assert wf.getframerate() == SAMPLE_RATE
            data = np.frombuffer(
                wf.readframes(wf.getnframes()), dtype=np.int16
            )
        assert data.size == _samples(200).size
        assert data[0] == 111
        assert data[-1] == 333

    def test_filename_carries_turn_id_and_confidence(self, tmp_path):
        spool = _spool(tmp_path)
        path = spool.save(
            preroll=_samples(10),
            captured=[_samples(10)],
            turn_id="abcd-1234",
            confidence=0.8123,
        )
        assert "abcd-1234" in path.name
        assert "c0.8123" in path.name
        assert path.suffix == ".wav"

    def test_empty_preroll_is_fine(self, tmp_path):
        spool = _spool(tmp_path)
        path = spool.save(
            preroll=np.empty(0, dtype=np.int16),
            captured=[_samples(20)],
            turn_id="t",
            confidence=0.9,
        )
        with wave.open(str(path), "rb") as wf:
            assert wf.getnframes() == _samples(20).size

    def test_no_audio_at_all_saves_nothing(self, tmp_path):
        spool = _spool(tmp_path)
        path = spool.save(
            preroll=np.empty(0, dtype=np.int16),
            captured=[],
            turn_id="t",
            confidence=0.9,
        )
        assert path is None

    def test_save_never_raises_on_unwritable_dir(self, tmp_path):
        target = tmp_path / "nope"
        target.write_text("a file, not a dir")
        spool = ClipSpool(spool_dir=target, max_spool_bytes=1024)
        path = spool.save(
            preroll=_samples(10),
            captured=[_samples(10)],
            turn_id="t",
            confidence=0.9,
        )
        assert path is None


def _read(path: Path) -> np.ndarray:
    with wave.open(str(path), "rb") as wf:
        return np.frombuffer(wf.readframes(wf.getnframes()), dtype=np.int16)


def _window1_end(path: Path) -> int | None:
    """window1_end_samples from the clip's RIFF LIST/INFO ICMT comment."""
    raw = path.read_bytes()
    i = raw.find(b"ICMT")
    if i < 0:
        return None
    size = int.from_bytes(raw[i + 4 : i + 8], "little")
    text = raw[i + 8 : i + 8 + size].rstrip(b"\0").decode()
    fields = dict(kv.split("=") for kv in text.split(";"))
    return int(fields["window1_end_samples"])


class TestClipTail:
    """.scratch/satellite-post-wake-endpointing/01: the clip records 1500 ms of
    mic audio past the end of window 1 (taken from frames the loop reads
    anyway, never a second ALSA read) and records where window 1 ended."""

    FRAME = 1280  # capture.FRAME_SAMPLES (80 ms)

    def _frames(self, n: int, value: int = 777):
        return [np.full(self.FRAME, value, dtype=np.int16) for _ in range(n)]

    def test_clip_is_preroll_window1_then_exactly_1500ms_tail(self, tmp_path):
        spool = _spool(tmp_path)
        preroll, captured = _samples(2000, 111), [_samples(800, 222)]
        spool.begin_tail_clip(
            preroll=preroll, captured=captured, turn_id="t1", confidence=0.9
        )
        # 1500 ms = 24000 samples = 18.75 frames: 19 frames completes it.
        for f in self._frames(19):
            spool.feed_tail(f)
        (path,) = list((tmp_path / "clips").glob("*.wav"))
        data = _read(path)
        end = preroll.size + captured[0].size
        assert data.size == end + SAMPLE_RATE * 1500 // 1000
        assert (data[:2000 * 16] == 111).all()
        assert (data[end - 1] == 222) and (data[end:] == 777).all()
        assert _window1_end(path) == end
        assert path.name.endswith("_t1_c0.9000.wav")

    def test_nothing_saved_until_the_tail_is_complete(self, tmp_path):
        spool = _spool(tmp_path)
        spool.begin_tail_clip(
            preroll=_samples(100), captured=[_samples(100)], turn_id="t", confidence=0.5
        )
        for f in self._frames(18):
            spool.feed_tail(f)
        assert not list((tmp_path / "clips").glob("*.wav"))
        spool.feed_tail(self._frames(1)[0])
        assert len(list((tmp_path / "clips").glob("*.wav"))) == 1
        # Later frames are not appended to a finished clip.
        spool.feed_tail(self._frames(1)[0])
        assert len(list((tmp_path / "clips").glob("*.wav"))) == 1

    def test_tail_frames_are_copied_not_referenced(self, tmp_path):
        spool = _spool(tmp_path)
        spool.begin_tail_clip(
            preroll=_samples(100), captured=[_samples(100)], turn_id="t", confidence=0.5
        )
        buf = np.full(self.FRAME, 5, dtype=np.int16)
        for _ in range(19):
            spool.feed_tail(buf)
            buf[:] = 9  # the loop reuses its buffers
        (path,) = list((tmp_path / "clips").glob("*.wav"))
        assert _read(path)[100 * 32] == 5

    def test_a_new_clip_flushes_a_partial_tail(self, tmp_path):
        spool = _spool(tmp_path)
        spool.begin_tail_clip(
            preroll=_samples(100), captured=[_samples(100)], turn_id="a", confidence=0.5
        )
        spool.feed_tail(self._frames(1)[0])
        spool.begin_tail_clip(
            preroll=_samples(100), captured=[_samples(100)], turn_id="b", confidence=0.5
        )
        (path,) = list((tmp_path / "clips").glob("*_a_*.wav"))
        assert _read(path).size == 3200 + self.FRAME
        assert _window1_end(path) == 3200

    def test_tee_feeds_every_consumed_frame_and_yields_it_unchanged(self, tmp_path):
        spool = _spool(tmp_path)
        tee = spool.tee_frames(iter(self._frames(25, 4)))
        first = next(tee)
        spool.begin_tail_clip(
            preroll=_samples(100), captured=[_samples(100)], turn_id="t", confidence=0.5
        )
        rest = list(tee)
        assert len(rest) == 24 and (first == 4).all()
        (path,) = list((tmp_path / "clips").glob("*.wav"))
        assert _read(path).size == 3200 + 24000

    def test_tee_flushes_a_partial_tail_at_end_of_stream(self, tmp_path):
        spool = _spool(tmp_path)
        tee = spool.tee_frames(iter(self._frames(3)))
        spool.begin_tail_clip(
            preroll=_samples(100), captured=[_samples(100)], turn_id="t", confidence=0.5
        )
        list(tee)
        (path,) = list((tmp_path / "clips").glob("*.wav"))
        assert _read(path).size == 3200 + 3 * self.FRAME

    def test_plain_save_writes_no_metadata_chunk(self, tmp_path):
        path = _spool(tmp_path).save(
            preroll=_samples(100), captured=[_samples(100)], turn_id="t", confidence=0.5
        )
        assert b"LIST" not in path.read_bytes()

    def test_default_budget_holds_a_day_of_tail_clips(self):
        # Worst case: 2 s preroll + 4 s hard-capped window 1 + 1.5 s tail.
        clip_bytes = 44 + 64 + 2 * SAMPLE_RATE * (2000 + 4000 + 1500) // 1000
        assert wake_clips.DEFAULT_MAX_SPOOL_MB * 1024 * 1024 // clip_bytes >= 400


class TestSpoolBound:
    def test_prunes_oldest_clips_beyond_byte_budget(self, tmp_path):
        # ~32 KB per 1 s clip at 16 kHz int16; budget of 100 KB holds 3 clips.
        spool = _spool(tmp_path, max_spool_bytes=100 * 1024)
        paths = [
            spool.save(
                preroll=_samples(0),
                captured=[_samples(1000)],
                turn_id=f"turn-{i}",
                confidence=0.9,
            )
            for i in range(5)
        ]
        surviving = sorted(p.name for p in spool.spool_dir.glob("*.wav"))
        assert paths[0].name not in surviving
        assert paths[-1].name in surviving
        total = sum(
            p.stat().st_size for p in spool.spool_dir.glob("*.wav")
        )
        assert total <= 100 * 1024


class TestUploader:
    def test_upload_puts_and_deletes_on_success(self, tmp_path, monkeypatch):
        spool = _spool(tmp_path, upload_url="http://nas:3200/wake-clips")
        path = spool.save(
            preroll=_samples(10),
            captured=[_samples(10)],
            turn_id="t1",
            confidence=0.9,
        )
        calls = []

        class _Resp:
            status_code = 201

            def raise_for_status(self):
                pass

        def fake_put(url, data=None, timeout=None, headers=None):
            calls.append((url, len(data)))
            return _Resp()

        monkeypatch.setattr(wake_clips.requests, "put", fake_put)
        spool.upload_pending()
        assert len(calls) == 1
        assert calls[0][0].endswith("/" + path.name)
        assert not path.exists()

    def test_upload_failure_keeps_clip_for_retry(self, tmp_path, monkeypatch):
        spool = _spool(tmp_path, upload_url="http://nas:3200/wake-clips")
        path = spool.save(
            preroll=_samples(10),
            captured=[_samples(10)],
            turn_id="t1",
            confidence=0.9,
        )

        def fake_put(url, data=None, timeout=None, headers=None):
            raise wake_clips.requests.ConnectionError("nas down")

        monkeypatch.setattr(wake_clips.requests, "put", fake_put)
        spool.upload_pending()  # must not raise
        assert path.exists()

    def test_no_upload_url_means_no_uploads(self, tmp_path, monkeypatch):
        spool = _spool(tmp_path)  # upload_url defaults to ""
        spool.save(
            preroll=_samples(10),
            captured=[_samples(10)],
            turn_id="t1",
            confidence=0.9,
        )

        def fake_put(*a, **k):  # pragma: no cover - must not be called
            raise AssertionError("PUT attempted with no upload_url")

        monkeypatch.setattr(wake_clips.requests, "put", fake_put)
        spool.upload_pending()

    def test_save_kicks_async_upload_when_url_set(self, tmp_path, monkeypatch):
        spool = _spool(tmp_path, upload_url="http://nas:3200/wake-clips")
        uploaded = threading.Event()

        class _Resp:
            status_code = 201

            def raise_for_status(self):
                pass

        def fake_put(url, data=None, timeout=None, headers=None):
            uploaded.set()
            return _Resp()

        monkeypatch.setattr(wake_clips.requests, "put", fake_put)
        spool.save_async(
            preroll=_samples(10),
            captured=[_samples(10)],
            turn_id="t1",
            confidence=0.9,
        )
        assert uploaded.wait(timeout=5.0)


class TestFromEnv:
    def test_disabled_without_spool_dir(self, monkeypatch):
        monkeypatch.delenv("RADIOBOX_WAKE_CLIPS_DIR", raising=False)
        assert wake_clips.from_env() is None

    def test_enabled_with_spool_dir(self, tmp_path, monkeypatch):
        monkeypatch.setenv("RADIOBOX_WAKE_CLIPS_DIR", str(tmp_path / "c"))
        monkeypatch.setenv(
            "RADIOBOX_WAKE_CLIPS_URL", "http://192.168.1.9:3200/wake-clips"
        )
        monkeypatch.setenv("RADIOBOX_WAKE_CLIPS_MAX_MB", "50")
        spool = wake_clips.from_env()
        assert spool is not None
        assert spool.upload_url == "http://192.168.1.9:3200/wake-clips"
        assert spool.max_spool_bytes == 50 * 1024 * 1024


# Producer side of the clip-format contract with tools/turn_audit, which cuts
# tail-bearing clips back to preroll + window 1 for ground truth, the ASR eval
# and wake replay. The tools tests parse this exact file; if the format moves,
# regenerate it here (RADIOBOX_REGEN_CLIP_FIXTURE=1) and fix the tools side.
TAIL_CLIP_FIXTURE = (
    Path(__file__).resolve().parents[2]
    / "tools/turn_audit/tests/fixtures/wake_clip_with_tail.wav"
)


def _contract_clip(tmp_path: Path) -> bytes:
    path = _spool(tmp_path).save(
        preroll=np.full(160, 1, dtype=np.int16),
        captured=[np.full(160, 2, dtype=np.int16)],
        turn_id="911ce25a-5cbe-48e5-ad64-f5c6e0247371",
        confidence=0.9,
        tail=np.full(320, 3, dtype=np.int16),
    )
    return path.read_bytes()


def test_tail_clip_bytes_match_the_turn_audit_fixture(tmp_path):
    import os

    data = _contract_clip(tmp_path)
    if os.environ.get("RADIOBOX_REGEN_CLIP_FIXTURE") == "1":
        TAIL_CLIP_FIXTURE.write_bytes(data)
    assert TAIL_CLIP_FIXTURE.read_bytes() == data, (
        "wake clip format changed: regenerate the turn_audit fixture and "
        "re-check tools/turn_audit clips.window1_end_samples"
    )
