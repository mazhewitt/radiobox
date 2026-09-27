"""``dispatch._execute_dispatch`` takes its wake-WAV source from the caller:
a synchronous source goes through ``_dispatch_and_arm`` on the calling
thread, an async one through ``dispatch_async``. No input-mode branch."""
import numpy as np
import pytest

import dispatch
from turn_policy import ActionKind, TurnAction, WavSource

ACTION = TurnAction(ActionKind.DISPATCH, wav_source=WavSource.PREROLL_PLUS_CAPTURE)


@pytest.mark.parametrize("synchronous,want", [(True, "sync"), (False, "async")])
def test_wake_source_picks_sync_or_async(monkeypatch, make_cfg, synchronous, want):
    calls = []
    monkeypatch.setattr(
        dispatch, "_dispatch_and_arm",
        lambda cfg, wav, **kw: calls.append(("sync", wav, kw["allow_reprompt"])),
    )
    monkeypatch.setattr(
        dispatch, "dispatch_async",
        lambda cfg, wav, **kw: calls.append(("async", wav, kw["allow_reprompt"])),
    )
    dispatch._execute_dispatch(
        make_cfg(),
        ACTION,
        turn_id="t",
        best_score=0.9,
        captured=[np.zeros(4, dtype=np.int16)],
        allow_reprompt=False,
        wake_wav_source=lambda p, c: (b"WAV", synchronous),
    )
    assert calls == [(want, b"WAV", False)]


def test_fixture_file_wav_reads_file_synchronously(make_cfg, tmp_path):
    f = tmp_path / "x.wav"
    f.write_bytes(b"RIFFdata")
    source = dispatch.fixture_file_wav(make_cfg(input_mode="fixture", fixture_path=f))
    assert source(None, []) == (b"RIFFdata", True)


def test_preroll_plus_capture_wav_prepends_preroll_async():
    pre = np.ones(3, dtype=np.int16)
    cap = [np.full(2, 2, dtype=np.int16)]
    wav, sync = dispatch.preroll_plus_capture_wav(pre, cap)
    assert sync is False
    assert wav == dispatch.encode_wav(np.concatenate([pre] + cap))
    assert dispatch.preroll_plus_capture_wav(None, cap)[0] == dispatch.encode_wav(cap[0])
