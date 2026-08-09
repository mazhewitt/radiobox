"""mlx-whisper ground-truth transcription, with a JSON cache.

Uses the mlx_whisper **Python API**, never the CLI: the CLI derives its
output filename from the input filename and breaks on the `_c<confidence>`
suffix wake clips carry (known landmine, see the 2026-07-24 manual audit).

mlx_whisper is Apple-silicon only and is an optional dependency (the
`transcribe` extra) so the rest of the package -- and its unit tests --
work on any machine. The import is deferred to first use so importing this
module never requires mlx_whisper to be installed.
"""
from __future__ import annotations

import json
from pathlib import Path
from typing import Callable

DEFAULT_MODEL = "mlx-community/whisper-large-v3-mlx"

# Radiobox is an English-only household device. Pin the language so short or
# noisy clips can't flip whisper's auto-detect into another language
# (observed 2026-08-09 on the wake corpus: TV bleed transcribed as Welsh,
# near-silence hallucinated as "Gracias.").
LANGUAGE = "en"

# Injectable so tests can stub out the actual model call.
TranscribeFn = Callable[[str], str]


def _mlx_transcribe(path: str, *, model: str = DEFAULT_MODEL) -> str:
    import mlx_whisper  # deferred import: Apple-silicon-only dependency

    result = mlx_whisper.transcribe(path, path_or_hf_repo=model, language=LANGUAGE)
    return str(result.get("text", "")).strip()


def load_cache(cache_path: Path) -> dict[str, str]:
    if not cache_path.is_file():
        return {}
    try:
        data = json.loads(cache_path.read_text())
    except (OSError, json.JSONDecodeError):
        return {}
    if not isinstance(data, dict):
        return {}
    return {str(k): str(v) for k, v in data.items()}


def save_cache(cache_path: Path, transcripts: dict[str, str]) -> None:
    cache_path.parent.mkdir(parents=True, exist_ok=True)
    cache_path.write_text(json.dumps(transcripts, indent=2, sort_keys=True))


def transcribe_clips(
    clip_paths: list[Path],
    *,
    cache_path: Path | None = None,
    model: str = DEFAULT_MODEL,
    transcribe_fn: TranscribeFn | None = None,
) -> dict[str, str]:
    """Return {filename: ground_truth_text} for every clip in `clip_paths`.

    Reuses `cache_path` (filename -> text JSON) for any clip already
    present, and only invokes mlx_whisper (or `transcribe_fn`, for tests)
    for cache misses. Updates the cache file with any newly transcribed
    clips when `cache_path` is given.
    """
    cached = load_cache(cache_path) if cache_path else {}
    out: dict[str, str] = {}
    newly_transcribed = False
    fn = transcribe_fn or (lambda p: _mlx_transcribe(p, model=model))
    for path in clip_paths:
        name = path.name
        if name in cached:
            out[name] = cached[name]
            continue
        text = fn(str(path))
        out[name] = text
        cached[name] = text
        newly_transcribed = True
    if cache_path and newly_transcribed:
        save_cache(cache_path, cached)
    return out
