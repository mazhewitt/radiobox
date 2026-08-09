"""CLI for the wake-clip corpus labeller.

Two subcommands:

* ``extract`` -- transcribe every clip (mlx-whisper, cached), join the span
  archive, and write ``features.jsonl`` (all clips), ``labels-auto.csv``
  (signal-agreement clips) and ``disagreements.json`` (the adjudication
  queue for `.scratch/wake-corpus-workflows/01`).
* ``enrich`` -- add a local Gemma (Ollama) audio description to every
  disagreement entry: verbatim speech, room-voice vs broadcast quality, or a
  sound-scene description where whisper heard nothing. Second opinion, fully
  on-LAN.
* ``merge`` -- fold adjudication verdicts back over the auto labels into the
  final ``labels.csv`` plus ``HUMAN-QUEUE.md`` for the residue.

Both operate on a local mirror of the NAS corpus; nothing here talks to the
NAS (pull with tar-over-ssh, push the outputs back the same way).
"""
from __future__ import annotations

import argparse
import csv
import json
import sys
from datetime import datetime
from pathlib import Path

from clips import parse_clip_filename
from transcribe import DEFAULT_MODEL, LANGUAGE, transcribe_clips
from wake_labels import agree, build_features, load_span_index, span_labels


def _padded_transcribe(path: str) -> str:
    """Transcribe with 1 s of silence padded around the clip. Wake clips are
    mostly ~1.2 s; bare whisper returns empty on a meaningful fraction of
    them, and padding recovers some (measured 2026-08-09: 1 of 3 empties).
    Deliberately local to the corpus labeller -- the nightly audit's
    ground-truth path stays byte-identical to what it always transcribed."""
    import tempfile
    import wave

    import mlx_whisper  # deferred: Apple-silicon-only, tests stub this

    with wave.open(path) as w:
        rate = w.getframerate()
        frames = w.readframes(w.getnframes())
    pad = b"\x00\x00" * rate  # 1 s of 16-bit silence
    with tempfile.NamedTemporaryFile(suffix=".wav") as tmp:
        with wave.open(tmp.name, "wb") as out:
            out.setnchannels(1)
            out.setsampwidth(2)
            out.setframerate(rate)
            out.writeframes(pad + frames + pad)
        result = mlx_whisper.transcribe(
            tmp.name, path_or_hf_repo=DEFAULT_MODEL, language=LANGUAGE
        )
    return str(result.get("text", "")).strip()

LABEL_FIELDS = [
    "clip_id",
    "turn_id",
    "ts",
    "confidence",
    "label",
    "label_source",
    "label_confidence",
]


def _clip_ts(raw: str) -> datetime:
    return datetime.strptime(raw, "%Y%m%dT%H%M%SZ")


def extract(clips_dir: Path, spans_dir: Path, out_dir: Path, limit: int | None) -> int:
    infos = []
    for wav in sorted(clips_dir.glob("date=*/*.wav")):
        info = parse_clip_filename(wav)
        if info is not None:
            infos.append(info)
    if limit:
        infos = infos[:limit]
    if not infos:
        print(f"no clips under {clips_dir}", file=sys.stderr)
        return 1

    def span_lines():
        for f in sorted(spans_dir.glob("date=*/spans.ndjson")):
            yield from f.open()

    idx = load_span_index(span_lines())
    labels = span_labels(idx)

    out_dir.mkdir(parents=True, exist_ok=True)
    transcripts = transcribe_clips(
        [i.path for i in infos],
        cache_path=out_dir / "transcripts-cache.json",
        transcribe_fn=_padded_transcribe,
    )

    auto_rows, disagreements = [], []
    with (out_dir / "features.jsonl").open("w") as feats:
        for info in infos:
            f = build_features(
                clip_id=info.path.name,
                clip_ts=_clip_ts(info.ts),
                confidence=info.confidence,
                transcript=transcripts.get(info.path.name, ""),
                idx=idx,
                turn_id=info.turn_id,
            )
            feats.write(json.dumps(f) + "\n")
            verdict = agree(f["span_label"], f["jarvis_heard"])
            row = {
                "clip_id": info.path.name,
                "turn_id": info.turn_id,
                "ts": f["ts"],
                "confidence": info.confidence,
            }
            if verdict == "disagreement":
                disagreements.append(f)
            else:
                auto_rows.append(
                    {
                        **row,
                        "label": verdict,
                        "label_source": "heuristic-agree",
                        "label_confidence": "high",
                    }
                )

    with (out_dir / "labels-auto.csv").open("w", newline="") as fh:
        w = csv.DictWriter(fh, fieldnames=LABEL_FIELDS)
        w.writeheader()
        w.writerows(auto_rows)
    (out_dir / "disagreements.json").write_text(json.dumps(disagreements, indent=1))

    n_true = sum(1 for r in auto_rows if r["label"] == "true_wake")
    n_false = len(auto_rows) - n_true
    print(
        f"clips={len(infos)} agreed={len(auto_rows)} "
        f"(true={n_true} false={n_false}) disagreements={len(disagreements)}"
    )
    return 0


# DELIBERATELY does not name the wake phrase: naming it primes the model to
# hallucinate hearing it (observed 2026-08-09 — the same clip described as
# "metal clinking" unprimed became "the speaker says 'hey jarvis'" when the
# prompt mentioned the phrase). The adjudicator compares transcriptions to
# the phrase itself; this second opinion must stay independent.
GEMMA_PROMPT = (
    "This is a short clip (1-5 s) captured by a home smart speaker's "
    "microphone. 1) Transcribe any speech verbatim. 2) Say whether the "
    "speech sounds like a person in the room or like TV/radio/broadcast "
    "audio. 3) If there is no speech, describe the sound precisely (e.g. "
    "music, mechanical noise, impacts, silence). Answer in one or two "
    "sentences."
)


def _gemma_describe(path: str, *, model: str = "gemma4:12b") -> str:
    """Audio second-opinion via local Ollama. Gemma 4 accepts audio through
    the `images` attachment field (verified 2026-08-09)."""
    import base64
    import urllib.request

    body = json.dumps(
        {
            "model": model,
            "stream": False,
            "messages": [
                {
                    "role": "user",
                    "content": GEMMA_PROMPT,
                    "images": [base64.b64encode(Path(path).read_bytes()).decode()],
                }
            ],
        }
    ).encode()
    req = urllib.request.Request(
        "http://localhost:11434/api/chat",
        body,
        {"Content-Type": "application/json"},
    )
    with urllib.request.urlopen(req, timeout=300) as resp:
        return str(json.load(resp).get("message", {}).get("content", "")).strip()


def enrich(out_dir: Path, clips_dir: Path, describe_fn=None) -> int:
    """Add `audio_description` to every disagreements.json entry (idempotent:
    entries that already carry one are skipped, so a crashed run resumes)."""
    fn = describe_fn or _gemma_describe
    dis_path = out_dir / "disagreements.json"
    entries = json.loads(dis_path.read_text())
    done = 0
    for e in entries:
        if e.get("audio_description"):
            continue
        day = e["ts"][:10]
        clip = clips_dir / f"date={day}" / e["clip_id"]
        if not clip.is_file():
            e["audio_description"] = "(clip file missing locally)"
            continue
        e["audio_description"] = fn(str(clip))
        done += 1
        dis_path.write_text(json.dumps(entries, indent=1))
    print(f"enriched {done} of {len(entries)} disagreement clips")
    return 0


def merge(out_dir: Path, verdicts_path: Path) -> int:
    """Combine labels-auto.csv + adjudication verdicts into labels.csv.

    Verdicts: JSON list of {clip_id, label: true_wake|false_wake|uncertain,
    rationale} -- the adjudication workflow's return value. `uncertain` rows
    land in HUMAN-QUEUE.md, not labels.csv. An optional per-verdict `source`
    field overrides the default "agent" label_source (used for the human
    review pass, whose verdicts outrank everything).
    """
    with (out_dir / "labels-auto.csv").open() as fh:
        rows = list(csv.DictReader(fh))
    by_clip = {
        json.loads(line)["clip_id"]: json.loads(line)
        for line in (out_dir / "features.jsonl").open()
    }
    queue = []
    for v in json.loads(verdicts_path.read_text()):
        feats = by_clip.get(v["clip_id"], {})
        if v["label"] == "uncertain":
            queue.append((v, feats))
            continue
        rows.append(
            {
                "clip_id": v["clip_id"],
                "turn_id": v["clip_id"].split("_")[1],
                "ts": feats.get("ts", ""),
                "confidence": feats.get("confidence", ""),
                "label": v["label"],
                "label_source": v.get("source", "agent"),
                "label_confidence": v.get("confidence", ""),
            }
        )
    rows.sort(key=lambda r: r["ts"])
    with (out_dir / "labels.csv").open("w", newline="") as fh:
        w = csv.DictWriter(fh, fieldnames=LABEL_FIELDS)
        w.writeheader()
        w.writerows(rows)

    lines = ["# Wake-clip human review queue", ""]
    for v, feats in queue:
        lines += [
            f"## {v['clip_id']}",
            f"- transcript: `{feats.get('transcript', '')!r}`",
            f"- span_label: {feats.get('span_label')}  confidence: {feats.get('confidence')}",
            f"- why queued: {v.get('rationale', '')}",
            "",
        ]
    (out_dir / "HUMAN-QUEUE.md").write_text("\n".join(lines))
    n_true = sum(1 for r in rows if r["label"] == "true_wake")
    print(
        f"labels.csv: {len(rows)} rows (true={n_true} false={len(rows) - n_true}); "
        f"human queue: {len(queue)}"
    )
    return 0


def main() -> int:
    p = argparse.ArgumentParser(prog="radiobox-wake-labels", description=__doc__)
    sub = p.add_subparsers(dest="cmd", required=True)
    ex = sub.add_parser("extract", help="transcribe + auto-label the corpus")
    ex.add_argument("--clips-dir", type=Path, required=True)
    ex.add_argument("--spans-dir", type=Path, required=True)
    ex.add_argument("--out-dir", type=Path, required=True)
    ex.add_argument("--limit", type=int, default=None)
    en = sub.add_parser("enrich", help="Gemma audio descriptions for disagreements")
    en.add_argument("--out-dir", type=Path, required=True)
    en.add_argument("--clips-dir", type=Path, required=True)
    mg = sub.add_parser("merge", help="fold adjudication verdicts into labels.csv")
    mg.add_argument("--out-dir", type=Path, required=True)
    mg.add_argument("--verdicts", type=Path, required=True)
    args = p.parse_args()
    if args.cmd == "extract":
        return extract(args.clips_dir, args.spans_dir, args.out_dir, args.limit)
    if args.cmd == "enrich":
        return enrich(args.out_dir, args.clips_dir)
    return merge(args.out_dir, args.verdicts)


if __name__ == "__main__":
    sys.exit(main())
