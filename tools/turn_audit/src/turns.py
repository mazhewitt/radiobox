"""Join wake clips, ground-truth transcripts, and Loki spans/log lines into
one TurnRecord per turn_id.

Spans carry turn_id directly. The two non-span orchestrator log lines
("[listen] post-ASR transcript ready", "[router] turn routed") don't -- they
are attached to a turn by timestamp proximity: whichever turn's `voice.asr`
(for post-ASR) or `voice.intent` (for router) span started closest in time,
within `TEXT_LINE_WINDOW_NS`.
"""
from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from clips import ClipInfo
from span_parse import Span

# Generous window: the post-ASR/router lines are logged within the same
# request as the voice.asr/voice.intent span, so they're always within a
# couple of seconds of it in practice. 10s comfortably covers ASR latency
# plus LLM latency without risking cross-turn bleed (turns are seconds to
# tens of seconds apart in the manual audit).
TEXT_LINE_WINDOW_NS = 10_000_000_000


@dataclass
class TurnRecord:
    turn_id: str
    clip: ClipInfo | None = None
    ground_truth: str = ""
    spans: list[Span] = field(default_factory=list)
    post_asr: dict[str, str] | None = None
    router: dict[str, str] | None = None

    def spans_for(self, stage: str) -> list[Span]:
        return [s for s in self.spans if s.stage == stage]

    def span(self, stage: str) -> Span | None:
        matches = self.spans_for(stage)
        return matches[0] if matches else None

    @property
    def orch_recv(self) -> Span | None:
        return self.span("orch.recv")

    @property
    def has_tts_error(self) -> bool:
        return bool(self.spans_for("orch.tts.error"))


def build_turn_records(
    *,
    clips: list[ClipInfo],
    ground_truth: dict[str, str],
    spans: list[Span],
    post_asr_lines: list[tuple[int, dict[str, str]]],
    router_lines: list[tuple[int, dict[str, str]]],
) -> dict[str, TurnRecord]:
    """Build one TurnRecord per turn, joining clips + spans.

    A turn exists only if it has a wake clip or a satellite capture span
    (`wake.capture*`). turn_ids seen only on orchestrator/resolver spans are
    turn_id propagation phantoms, not wake events: they are dropped before
    the proximity join so they can't capture post-ASR/router lines (see
    `orphan_span_turn_ids`).

    `ground_truth` maps clip filename -> transcribed text.
    `post_asr_lines`/`router_lines` are (ts_ns, parsed_fields) pairs, already
    parsed by span_parse.parse_post_asr_line / parse_router_line.
    """
    records: dict[str, TurnRecord] = {}

    def get(turn_id: str) -> TurnRecord:
        if turn_id not in records:
            records[turn_id] = TurnRecord(turn_id=turn_id)
        return records[turn_id]

    for clip in clips:
        rec = get(clip.turn_id)
        rec.clip = clip
        rec.ground_truth = ground_truth.get(clip.path.name, "")

    for s in spans:
        if not s.turn_id:
            continue
        get(s.turn_id).spans.append(s)

    for turn_id in [t for t, rec in records.items() if not _is_wake_turn(rec)]:
        del records[turn_id]

    # Attach the two turn_id-less text lines by nearest voice.asr /
    # voice.intent span start time.
    _attach_by_proximity(records, post_asr_lines, anchor_stage="voice.asr", field_name="post_asr")
    _attach_by_proximity(records, router_lines, anchor_stage="voice.intent", field_name="router")

    return records


def _is_wake_turn(rec: TurnRecord) -> bool:
    return rec.clip is not None or any(s.stage.startswith("wake.capture") for s in rec.spans)


def orphan_span_turn_ids(*, clips: list[ClipInfo], spans: list[Span]) -> set[str]:
    """turn_ids that `build_turn_records` drops: seen on spans, but with no
    wake clip and no `wake.capture*` span."""
    wake_ids = {c.turn_id for c in clips} | {
        s.turn_id for s in spans if s.turn_id and s.stage.startswith("wake.capture")
    }
    return {s.turn_id for s in spans if s.turn_id and s.turn_id not in wake_ids}


def _attach_by_proximity(
    records: dict[str, TurnRecord],
    lines: list[tuple[int, dict[str, str]]],
    *,
    anchor_stage: str,
    field_name: str,
) -> None:
    anchors = [
        (rec.turn_id, span.t_start_unix_ns)
        for rec in records.values()
        for span in rec.spans_for(anchor_stage)
    ]
    for ts_ns, fields in lines:
        best_turn_id = None
        best_delta = None
        for turn_id, anchor_ts in anchors:
            delta = abs(anchor_ts - ts_ns)
            if delta > TEXT_LINE_WINDOW_NS:
                continue
            if best_delta is None or delta < best_delta:
                best_delta = delta
                best_turn_id = turn_id
        if best_turn_id is not None:
            setattr(records[best_turn_id], field_name, fields)
