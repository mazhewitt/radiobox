import json
import sys
import types

import transcribe


# spec: turn-audit/cache-miss-transcribes-and-updates-the-cache
def test_cache_miss_transcribes_with_large_v3_in_english_and_writes_cache(
    tmp_path, monkeypatch
):
    calls = []

    def fake_mlx_transcribe(path, **kwargs):
        calls.append((path, kwargs))
        return {"text": " play radio four "}

    monkeypatch.setitem(
        sys.modules,
        "mlx_whisper",
        types.SimpleNamespace(transcribe=fake_mlx_transcribe),
    )
    clip = tmp_path / "miss.wav"
    clip.write_bytes(b"not a riff file")
    cache_path = tmp_path / "cache.json"
    cache_path.write_text(json.dumps({"other.wav": "cached"}))

    out = transcribe.transcribe_clips([clip], cache_path=cache_path)

    assert calls == [
        (
            str(clip),
            {
                "path_or_hf_repo": "mlx-community/whisper-large-v3-mlx",
                "language": "en",
            },
        )
    ]
    assert out == {"miss.wav": "play radio four"}
    assert json.loads(cache_path.read_text()) == {
        "other.wav": "cached",
        "miss.wav": "play radio four",
    }
