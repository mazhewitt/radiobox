"""End-to-end tests for wake_labels_cli against fixture dirs (no mlx --
the transcript cache is pre-warmed so transcribe_clips never misses)."""
from __future__ import annotations

import base64
import csv
import json
import sys
import types
import wave

import wake_labels_cli


def test_padded_transcribe_pins_english_and_pads(monkeypatch, tmp_path):
    clip = tmp_path / "clip.wav"
    with wave.open(str(clip), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(16000)
        w.writeframes(b"\x01\x00" * 1600)  # 100 ms

    calls = {}

    def fake_transcribe(path, **kwargs):
        with wave.open(path) as w:
            calls["nframes"] = w.getnframes()
        calls.update(kwargs)
        return {"text": " padded "}

    monkeypatch.setitem(
        sys.modules, "mlx_whisper", types.SimpleNamespace(transcribe=fake_transcribe)
    )
    assert wake_labels_cli._padded_transcribe(str(clip)) == "padded"
    assert calls["language"] == "en"
    assert calls["nframes"] == 1600 + 2 * 16000  # 1 s of silence each side


def _mk_corpus(tmp_path, clips: dict[str, str], span_lines: list[str]):
    clips_dir = tmp_path / "clips"
    day = clips_dir / "date=2026-08-01"
    day.mkdir(parents=True)
    for name in clips:
        (day / name).write_bytes(b"RIFF")
    spans_dir = tmp_path / "spans" / "date=2026-08-01"
    spans_dir.mkdir(parents=True)
    (spans_dir / "spans.ndjson").write_text("\n".join(span_lines))
    out_dir = tmp_path / "out"
    out_dir.mkdir()
    (out_dir / "transcripts-cache.json").write_text(json.dumps(clips))
    return clips_dir, tmp_path / "spans", out_dir


TRUE_CLIP = "20260801T100000Z_aaaaaaaa-1111-2222-3333-444444444444_c0.9100.wav"
FALSE_CLIP = "20260801T110000Z_bbbbbbbb-1111-2222-3333-444444444444_c0.8000.wav"
DISAGREE_CLIP = "20260801T120000Z_cccccccc-1111-2222-3333-444444444444_c0.8500.wav"


def _span(ts, stage, turn_id, **attrs):
    return json.dumps({"ts": ts, "stage": stage, "turn_id": turn_id, "attrs": attrs})


def _fixture(tmp_path):
    return _mk_corpus(
        tmp_path,
        clips={
            TRUE_CLIP: "hey jarvis play radio four",
            FALSE_CLIP: "",
            DISAGREE_CLIP: "loud rumbling",  # no jarvis, but span says dispatched
        },
        span_lines=[
            _span("2026-08-01T10:00:00.0Z", "wake.capture",
                  "aaaaaaaa-1111-2222-3333-444444444444",
                  wake_confidence=0.91, vad_speech_ms=500),
            _span("2026-08-01T11:00:00.0Z", "wake.capture",
                  "bbbbbbbb-1111-2222-3333-444444444444",
                  wake_confidence=0.80, vad_speech_ms=0),
            _span("2026-08-01T12:00:00.0Z", "wake.capture",
                  "cccccccc-1111-2222-3333-444444444444",
                  wake_confidence=0.85, vad_speech_ms=0),
            _span("2026-08-01T12:00:04.0Z", "wake.dispatch",
                  "cccccccc-1111-2222-3333-444444444444"),
        ],
    )


def test_extract_splits_agreement_and_disagreement(tmp_path, capsys):
    clips_dir, spans_dir, out_dir = _fixture(tmp_path)
    assert wake_labels_cli.extract(clips_dir, spans_dir, out_dir, None) == 0
    rows = list(csv.DictReader((out_dir / "labels-auto.csv").open()))
    by_clip = {r["clip_id"]: r["label"] for r in rows}
    assert by_clip == {TRUE_CLIP: "true_wake", FALSE_CLIP: "false_wake"}
    dis = json.loads((out_dir / "disagreements.json").read_text())
    assert [d["clip_id"] for d in dis] == [DISAGREE_CLIP]
    # every clip appears in features.jsonl regardless of bucket
    feats = [json.loads(l) for l in (out_dir / "features.jsonl").open()]
    assert len(feats) == 3


def test_enrich_adds_descriptions_and_is_idempotent(tmp_path, capsys):
    clips_dir, spans_dir, out_dir = _fixture(tmp_path)
    wake_labels_cli.extract(clips_dir, spans_dir, out_dir, None)
    calls = []

    def fake_describe(path):
        calls.append(path)
        return "metallic clinking, no speech"

    assert wake_labels_cli.enrich(out_dir, clips_dir, describe_fn=fake_describe) == 0
    dis = json.loads((out_dir / "disagreements.json").read_text())
    assert dis[0]["audio_description"] == "metallic clinking, no speech"
    assert len(calls) == 1
    # second run must not re-describe already-enriched entries
    wake_labels_cli.enrich(out_dir, clips_dir, describe_fn=fake_describe)
    assert len(calls) == 1


def test_merge_folds_verdicts_and_queues_uncertain(tmp_path):
    clips_dir, spans_dir, out_dir = _fixture(tmp_path)
    wake_labels_cli.extract(clips_dir, spans_dir, out_dir, None)
    verdicts = tmp_path / "verdicts.json"
    verdicts.write_text(
        json.dumps(
            [
                {"clip_id": DISAGREE_CLIP, "label": "uncertain",
                 "rationale": "dispatch but no phrase; could be media speech"}
            ]
        )
    )
    assert wake_labels_cli.merge(out_dir, verdicts) == 0
    rows = list(csv.DictReader((out_dir / "labels.csv").open()))
    assert len(rows) == 2  # uncertain stays out of labels.csv
    queue = (out_dir / "HUMAN-QUEUE.md").read_text()
    assert DISAGREE_CLIP in queue

    verdicts.write_text(
        json.dumps([{"clip_id": DISAGREE_CLIP, "label": "false_wake",
                     "rationale": "media speech, no phrase"}])
    )
    wake_labels_cli.merge(out_dir, verdicts)
    rows = list(csv.DictReader((out_dir / "labels.csv").open()))
    assert {r["clip_id"]: r["label_source"] for r in rows}[DISAGREE_CLIP] == "agent"
    assert {r["clip_id"]: r["turn_id"] for r in rows}[DISAGREE_CLIP] == (
        "cccccccc-1111-2222-3333-444444444444"
    )


def _gemini_stub_response(text):
    return {"candidates": [{"content": {"parts": [{"text": text}]}}]}


def test_gemini_describe_sends_wav_as_audio_inline_data(monkeypatch, tmp_path):
    """Gemini takes audio natively via inline_data with an audio/wav mime type
    -- NOT through Gemma's `images` attachment hack. Getting the part shape
    wrong makes the API either reject the call or silently ignore the audio,
    which is how the Gemma `audio`-field mistake burned us on 2026-08-09."""
    clip = tmp_path / "clip.wav"
    clip.write_bytes(b"RIFF" + b"\0" * 40)
    sent = {}

    def fake_post(url, body, headers, timeout):
        sent["url"] = url
        sent["body"] = json.loads(body)
        return _gemini_stub_response("A person in the room says hello.")

    monkeypatch.setattr(wake_labels_cli, "_post_json", fake_post)
    out = wake_labels_cli._gemini_describe(str(clip), api_key="test-key")

    assert out == "A person in the room says hello."
    parts = sent["body"]["contents"][0]["parts"]
    inline = [p["inline_data"] for p in parts if "inline_data" in p]
    assert len(inline) == 1, f"expected exactly one audio part, got {parts}"
    assert inline[0]["mime_type"] == "audio/wav"
    assert base64.b64decode(inline[0]["data"]) == clip.read_bytes()
    # The key must never travel in the URL query (it lands in logs/history).
    assert "test-key" not in sent["url"]


def test_gemini_describe_reuses_the_unprimed_prompt():
    """Priming is model-independent: naming the wake phrase makes the model
    hallucinate hearing it. The Gemini path must reuse the same audited
    prompt as the Gemma path, never its own copy."""
    assert wake_labels_cli.GEMINI_PROMPT is wake_labels_cli.GEMMA_PROMPT
    for banned in ("jarvis", "hey jarvis", "wake word", "wake phrase"):
        assert banned not in wake_labels_cli.GEMMA_PROMPT.lower()
