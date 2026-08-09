"""Wake-clip corpus auto-labelling: span heuristic x transcript agreement.

Two independent signals per clip, combined by agreement:

1. Span label -- the 20 s follow-up heuristic over the NDJSON span archive
   (permanent home of `.scratch/wake-false-activation-reduction/
   wake_threshold.py`): a wake is TRUE if speech was captured, a dispatch
   followed within 20 s, or the user retried the wake within 20 s.
2. Transcript label -- fuzzy "jarvis" presence in the clip's local whisper
   transcript. The clip holds the preroll (wake phrase, possibly truncated
   at the front) plus the first capture window, so a real wake usually
   contains the phrase even when nothing followed it.

Agreement labels the clip outright; disagreement sends it to the
adjudication queue (`.scratch/wake-corpus-workflows/01`). The two signals
fail in opposite directions -- the span heuristic calls a noise-dispatch
TRUE, the transcript check calls a wake-word-only utterance FALSE -- which
is what makes their agreement trustworthy.
"""
from __future__ import annotations

import json
from dataclasses import dataclass, field
from datetime import datetime, timedelta
from difflib import SequenceMatcher
from typing import Iterable

FOLLOW_UP_WINDOW_S = 20
# SequenceMatcher ratio floor for a token (or adjacent-token join) to count
# as "jarvis". 0.75 keeps truncated renderings ("arvis" 0.91, "javis" 0.91,
# "jar vis" joined 1.0) while rejecting the known confusables ("job is"
# joined 0.55, "harvest" 0.62, "service" 0.62).
JARVIS_RATIO = 0.75


def parse_span_ts(raw: str) -> datetime:
    """Span archive timestamps are RFC3339 with nanoseconds; trim to micros."""
    raw = raw.rstrip("Z")
    head, _, frac = raw.partition(".")
    return datetime.fromisoformat(head + ("." + frac[:6] if frac else ""))


@dataclass
class WakeEvent:
    turn_id: str
    ts: datetime
    confidence: float
    speech: bool = False
    vad_speech_ms: int = 0
    vad_endpointed: bool = False
    vad_no_speech_bailed: bool = False
    preroll_boundary_speech: bool = False


@dataclass
class SpanIndex:
    """Everything the labeller and the feature builder need from the archive."""

    events: list[WakeEvent] = field(default_factory=list)
    dispatches: list[datetime] = field(default_factory=list)
    turn_spans: dict[str, list[dict]] = field(default_factory=dict)

    def event_for(self, turn_id: str) -> WakeEvent | None:
        for e in self.events:
            if e.turn_id == turn_id:
                return e
        return None


_TIMELINE_STAGES = {
    "wake.capture",
    "wake.capture_after_boop",
    "wake.dispatch",
    "voice.asr",
    "orch.recv",
    "orch.tts.confirm",
    "orch.tts.error",
    "follow_up.capture",
}


def _truthy(v) -> bool:
    return v in (True, "True", "true", 1, "1")


def load_span_index(lines: Iterable[str]) -> SpanIndex:
    """Build the labelling index from raw spans.ndjson lines (any order,
    duplicates tolerated -- the archive replays days on NAS outages)."""
    idx = SpanIndex()
    by_turn: dict[str, WakeEvent] = {}
    seen: set[tuple] = set()
    for line in lines:
        try:
            r = json.loads(line)
        except (json.JSONDecodeError, TypeError):
            continue
        key = (r.get("ts"), r.get("stage"), r.get("turn_id"))
        if key in seen:
            continue
        seen.add(key)
        stage = r.get("stage")
        attrs = r.get("attrs") or {}
        ts = parse_span_ts(r["ts"]) if r.get("ts") else None
        turn_id = r.get("turn_id")
        if stage == "wake.capture" and attrs.get("wake_confidence") is not None:
            ev = by_turn.setdefault(
                turn_id,
                WakeEvent(
                    turn_id=turn_id,
                    ts=ts,
                    confidence=float(attrs["wake_confidence"]),
                ),
            )
            ev.vad_speech_ms = max(ev.vad_speech_ms, int(attrs.get("vad_speech_ms") or 0))
            ev.vad_endpointed = ev.vad_endpointed or _truthy(attrs.get("vad_endpointed"))
            ev.vad_no_speech_bailed = ev.vad_no_speech_bailed or _truthy(
                attrs.get("vad_no_speech_bailed")
            )
            ev.preroll_boundary_speech = ev.preroll_boundary_speech or _truthy(
                attrs.get("preroll_boundary_speech")
            )
            if ev.vad_endpointed or ev.vad_speech_ms > 0:
                ev.speech = True
        elif stage == "wake.capture_after_boop":
            ev = by_turn.get(turn_id)
            if ev is not None and (
                _truthy(attrs.get("vad_endpointed"))
                or int(attrs.get("vad_speech_ms") or 0) > 0
            ):
                ev.speech = True
        elif stage in ("wake.dispatch", "follow_up.capture") and ts is not None:
            idx.dispatches.append(ts)
        if stage in _TIMELINE_STAGES and turn_id and ts is not None:
            idx.turn_spans.setdefault(turn_id, []).append(
                {"stage": stage, "ts": ts, "attrs": attrs}
            )
    idx.events = sorted(by_turn.values(), key=lambda e: e.ts)
    idx.dispatches.sort()
    return idx


def span_labels(idx: SpanIndex) -> dict[str, bool]:
    """The 20 s follow-up heuristic, per turn_id. TRUE = speech captured, or
    a dispatch within the window, or a retry wake within the window."""
    window = timedelta(seconds=FOLLOW_UP_WINDOW_S)
    out: dict[str, bool] = {}
    events = idx.events
    for i, ev in enumerate(events):
        label = ev.speech
        if not label:
            label = any(ev.ts <= d <= ev.ts + window for d in idx.dispatches)
        if not label:
            label = any(
                0 < (later.ts - ev.ts).total_seconds() <= FOLLOW_UP_WINDOW_S
                for later in events[i + 1 : i + 5]
            )
        out[ev.turn_id] = label
    return out


def jarvis_present(transcript: str) -> bool:
    """Fuzzy wake-phrase presence: any token, or any adjacent-token join,
    within JARVIS_RATIO of "jarvis". Joins catch ASR splits ("jar vis");
    the per-token ratio catches preroll truncation ("...arvis")."""
    tokens = [
        "".join(ch for ch in tok.lower() if ch.isalpha())
        for tok in transcript.split()
    ]
    tokens = [t for t in tokens if t]
    candidates = tokens + [a + b for a, b in zip(tokens, tokens[1:])]
    return any(
        SequenceMatcher(None, c, "jarvis").ratio() >= JARVIS_RATIO
        for c in candidates
    )


def agree(span_true: bool | None, jarvis: bool) -> str:
    """Combine the two signals. `span_true is None` means the clip has no
    span record (archive gap) -- one signal alone never auto-labels."""
    if span_true is None:
        return "disagreement"
    if span_true and jarvis:
        return "true_wake"
    if not span_true and not jarvis:
        return "false_wake"
    return "disagreement"


def build_features(
    clip_id: str,
    clip_ts: datetime,
    confidence: float,
    transcript: str,
    idx: SpanIndex,
    turn_id: str,
) -> dict:
    """The evidence JSON one adjudication agent sees for one clip. Everything
    audio-derived is precomputed here -- agents never hear the clip."""
    ev = idx.event_for(turn_id)
    span_lbl = span_labels(idx).get(turn_id) if ev is not None else None
    timeline = []
    base = ev.ts if ev is not None else clip_ts
    for span in idx.turn_spans.get(turn_id, []):
        entry = {
            "stage": span["stage"],
            "offset_ms": int((span["ts"] - base).total_seconds() * 1000),
        }
        keep = {
            k: v
            for k, v in span["attrs"].items()
            if k
            in (
                "vad_speech_ms",
                "vad_endpointed",
                "vad_no_speech_bailed",
                "no_speech_ms",
                "route_path",
                "skill",
                "via",
                "outcome",
                "non_speech_discarded",
                "stripped_empty",
                "reprompt",
                "transcript_len",
                "error_kind",
            )
        }
        if keep:
            entry["attrs"] = keep
        timeline.append(entry)
    timeline.sort(key=lambda t: t["offset_ms"])
    prev_gap = next_gap = None
    retries = 0
    if ev is not None:
        others = [e for e in idx.events if e.turn_id != turn_id]
        before = [e for e in others if e.ts < ev.ts]
        after = [e for e in others if e.ts > ev.ts]
        if before:
            prev_gap = round((ev.ts - before[-1].ts).total_seconds(), 1)
        if after:
            next_gap = round((after[0].ts - ev.ts).total_seconds(), 1)
        retries = sum(
            1
            for e in after
            if (e.ts - ev.ts).total_seconds() <= FOLLOW_UP_WINDOW_S
        )
    return {
        "clip_id": clip_id,
        "ts": clip_ts.isoformat() + "Z",
        "utc_hour": clip_ts.hour,
        "confidence": confidence,
        "transcript": transcript,
        "jarvis_heard": jarvis_present(transcript),
        "span_label": span_lbl,
        "vad": {
            "speech_ms": ev.vad_speech_ms if ev else None,
            "endpointed": ev.vad_endpointed if ev else None,
            "no_speech_bailed": ev.vad_no_speech_bailed if ev else None,
            "preroll_boundary_speech": ev.preroll_boundary_speech if ev else None,
        },
        "turn_timeline": timeline,
        "prev_wake_gap_s": prev_gap,
        "next_wake_gap_s": next_gap,
        "retries_within_20s": retries,
    }
