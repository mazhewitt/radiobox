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
