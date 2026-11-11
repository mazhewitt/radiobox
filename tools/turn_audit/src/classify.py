"""Per-turn taxonomy: non-command / success / failure{bucket}.

v1, heuristic-only (no LLM judge) per the issue's explicit direction --
"misroute detection heuristic first ... no LLM judge in v1; record as
future work." Buckets, in the order they're checked (Shape step 4):

    non-command   -- no follow-up, garbage/courtesy ground truth, or
                     wake-phrase-only.
    vad-bail      -- both capture windows bailed on no-speech, but the
                     ground-truth clip transcript shows real speech.
    asr-divergence -- ground truth (mlx-whisper large-v3 on the clip audio)
                     materially disagrees with prod's own transcript of the
                     SAME audio (only checked when window 1 didn't bail --
                     otherwise prod's transcript came from window 2 audio
                     the clip doesn't contain, and the comparison is
                     meaningless).
    misroute      -- an unambiguous command keyword (stop/volume/timer/...)
                     doesn't match the skill that actually handled the turn.
    skill-error   -- orch.recv outcome is a known app-level error
                     (unknown_entity, validation, no_speech, ...).
    tts-error     -- Piper itself failed to speak (orch.tts.error span not
                     ok), with no clearer upstream cause.
    success       -- none of the above; orch.recv completed ok.

Taxonomy decision: this scores INTENT FULFILMENT, not whether the
orchestrator recovered gracefully. A turn whose voice.intent span has
state_change.salvaged=true (issue 04's prose-salvage path) still buckets
as failure:misroute if the salvaged action went to the wrong skill --
misroute is checked (step 4) before skill-error/tts-error regardless of
whether a downstream salvage happened to produce SOME state change. The
salvaged flag is exposed on TurnRecord and rolled up separately into the
daily metrics (`salvaged_state_changes`) precisely so "salvage saved a
turn from total silence" and "salvage still landed on the wrong skill"
stay distinguishable in the report, instead of the classifier silently
treating "salvaged" as a synonym for "successful".
"""
from __future__ import annotations

import re
from dataclasses import dataclass

from turns import TurnRecord

# Leading noise words that are either the (mis-heard) wake phrase itself or
# common ASR filler around it. Stripped before judging whether a ground
# -truth or transcript string carries real command content. Deliberately
# small and specific -- this is a labelling heuristic, not the production
# wake-strip (crates/radiobox-orchestrator/src/wake_phrase.rs), and errs
# toward under-stripping (leaving noise in) rather than eating real content.
WAKE_NOISE = {
    "jarvis", "javis", "javas", "java", "hey", "hi", "ok", "okay",
    "great", "good", "job", "is", "the", "day", "your", "my", "this",
    "please", "all",
}

COURTESY_PREFIXES = ("thank you", "thanks")

# Unambiguous single-skill command words, used both to sanity-check routing
# (misroute) and to tell a garbled-but-real command attempt apart from true
# non-command noise.
KEYWORD_EXPECTED_SKILL = {
    "stop": "playback-control",
    "pause": "playback-control",
    "resume": "playback-control",
    "volume": "playback-control",
    "louder": "playback-control",
    "quieter": "playback-control",
    "mute": "playback-control",
    "forward": "playback-control",
    "rewind": "playback-control",
    "seek": "playback-control",
    "skip": "playback-control",
    "timer": "timer",
    "alarm": "timer",
    "reminder": "timer",
    "spotify": "spotify",
    "weather": "weather",
}

# Outcomes the orchestrator sets on orch.recv/orch.recv-equivalent spans
# for a known app-level error (crates/radiobox-orchestrator/src/http/
# listen/mod.rs, crates/radiobox-orchestrator/src/http/say.rs -- `outcome`
# attr = `app_error.kind()` or the literal "no_speech").
ERROR_OUTCOMES = {
    "unknown_entity", "validation", "no_speech", "not_found",
    "unreachable", "internal", "timeout",
}

# The terminal outcome the orchestrator stamps on orch.recv when a turn was
# claimed by the courtesy pre-claim ("thank you", "thanks jarvis"): a
# deliberate non-command that plays nothing, speaks nothing and is NOT an
# error (crates/radiobox-orchestrator/src/skills/courtesy.rs).
COURTESY_OUTCOME = "courtesy"

DIVERGENCE_OVERLAP_THRESHOLD = 0.5

_WORD_RE = re.compile(r"[a-z0-9']+")


def normalize_tokens(text: str) -> list[str]:
    tokens = _WORD_RE.findall(text.lower())
    return [t for t in tokens if t not in WAKE_NOISE]


def _is_courtesy(text: str) -> bool:
    low = text.strip().lower()
    return any(low.startswith(p) for p in COURTESY_PREFIXES)


_STEM_LEN = 5


def _stem(token: str) -> str:
    """Crude stem (first 5 chars) so minor ASR spelling/tense variance
    ("increase" vs "increased") doesn't register as divergence -- this is
    a labelling heuristic, not a linguistic stemmer."""
    return token[:_STEM_LEN]


def _token_overlap(a: list[str], b: list[str]) -> float:
    """Jaccard-style overlap over stemmed content tokens (post wake-noise
    strip). Returns 1.0 (no divergence) when either side has nothing to
    compare."""
    sa, sb = {_stem(t) for t in a}, {_stem(t) for t in b}
    if not sa or not sb:
        return 1.0
    return len(sa & sb) / len(sa | sb)


@dataclass(frozen=True)
class Classification:
    bucket: str  # "unobserved" | "non_command" | "success" | "failure:<subtype>"
    reason: str


def _vad_windows(rec: TurnRecord) -> tuple[bool, bool, bool]:
    """Return (window1_bailed, window2_present, window2_bailed)."""
    w1 = rec.span("wake.capture")
    w2 = rec.span("wake.capture_after_boop")
    w1_bailed = bool(w1 and w1.attrs.get("vad_no_speech_bailed"))
    w2_present = w2 is not None
    w2_bailed = bool(w2 and w2.attrs.get("vad_no_speech_bailed"))
    return w1_bailed, w2_present, w2_bailed


UNOBSERVED_REASON = "no logs shipped for this turn (Loki gap)"


def classify_turn(rec: TurnRecord) -> Classification:
    # 0. unobserved: a wake clip exists but no component's spans reached
    # Loki, so there is nothing to judge the turn by.
    if rec.clip is not None and not rec.spans:
        return Classification("unobserved", UNOBSERVED_REASON)

    gt = rec.ground_truth or ""
    gt_tokens = normalize_tokens(gt)

    w1_bailed, w2_present, w2_bailed = _vad_windows(rec)
    both_bailed = w1_bailed and w2_present and w2_bailed

    recv = rec.orch_recv
    has_recv = recv is not None

    post_asr = rec.post_asr or {}
    stripped_transcript = post_asr.get("stripped_transcript", "")
    stripped_content = normalize_tokens(stripped_transcript) if stripped_transcript else []
    wake_phrase_only = bool(post_asr) and not stripped_content

    # Ground truth is of preroll + the FIRST capture window only: clips
    # saved since .scratch/satellite-post-wake-endpointing/01 also carry a
    # ~1500 ms post-window-1 tail, which transcribe.transcribe_clips cuts
    # off (clips.window1_wav) so these buckets mean what they did. When
    # window 1 bailed on no-speech AND window 2 recaptured successfully,
    # whatever the orchestrator actually processed came from window 2's
    # audio, which the clip doesn't contain -- so the clip's ground truth
    # is not a reliable signal of what was said (e.g. a real "forward 25
    # minutes" command can produce a clip transcript of unrelated preroll
    # noise, "thank you jarvis" -- large-v3 hallucinating on
    # near-silence). In that one case, the courtesy check uses prod's own
    # transcript of window 2 instead of the clip. Every other case (window
    # 1 captured the real audio directly, or both windows bailed and the
    # clip is the only signal at all) trusts the clip ground truth.
    window2_recaptured = w1_bailed and w2_present and not w2_bailed
    courtesy_source = post_asr.get("raw_transcript", "") if window2_recaptured else gt
    courtesy = _is_courtesy(courtesy_source) if courtesy_source else False

    # 1. non-command
    # The orchestrator's own verdict wins over the text heuristic: a turn it
    # terminated as a courtesy phrase is a non-command whatever the clip
    # transcript looks like, and must not reach the error-outcome or
    # divergence checks below.
    if recv is not None and recv.attrs.get("outcome") == COURTESY_OUTCOME:
        return Classification("non_command", "courtesy phrase (orchestrator pre-claim)")
    if courtesy:
        return Classification("non_command", "courtesy phrase (thank you/thanks)")
    if wake_phrase_only:
        return Classification("non_command", "post-ASR transcript is wake-phrase-only")
    if not both_bailed and not has_recv:
        return Classification("non_command", "no orchestrator activity recorded for this turn_id")

    # 2. vad-bail
    if both_bailed:
        if gt_tokens and not courtesy:
            return Classification(
                "failure:vad-bail",
                f"vad_no_speech_bailed both windows but ground truth={gt!r} shows speech",
            )
        return Classification("non_command", "vad bailed both windows, no audible speech in clip")

    # 3. asr-divergence (only trustworthy when window 1 wasn't bailed --
    # otherwise the clip's audio isn't what prod ASR actually transcribed).
    # Also only flagged when the turn *didn't* otherwise cleanly succeed:
    # ground truth is large-v3 on a ~1.2s clip that sometimes disagrees
    # sharply with small.en's own transcript of the same audio (word-level
    # ASR variance) even when the command still routed and completed
    # correctly (`recv.ok=True`, no error outcome) -- flagging that as a
    # failure produced false positives against the manual audit (e.g.
    # turn `a24b3580`: clip ground truth "job is playing with your
    # phone." vs prod "good job, it was a play radio 4.", but the turn
    # played radio 4 successfully). A clean `ok=True`/no-outcome recv is
    # itself the stronger signal that whatever prod actually heard worked.
    prod_raw = post_asr.get("raw_transcript", "")
    recv_looks_clean = recv is not None and recv.ok and not recv.attrs.get("outcome")
    if not w1_bailed and gt_tokens and prod_raw and not recv_looks_clean:
        prod_tokens = normalize_tokens(prod_raw)
        overlap = _token_overlap(gt_tokens, prod_tokens)
        if overlap < DIVERGENCE_OVERLAP_THRESHOLD:
            return Classification(
                "failure:asr-divergence",
                f"ground truth={gt!r} vs prod transcript={prod_raw!r} overlap={overlap:.2f}",
            )

    # 4. misroute (keyword vs. skill sanity check) -- checked against
    # whichever real-ASR text is available (prod transcript preferred,
    # falls back to ground truth for turns with no post_asr line).
    check_text = prod_raw or gt
    check_tokens = normalize_tokens(check_text)
    skill = (recv.attrs.get("skill") if recv else None) or (rec.router or {}).get("skill")
    if skill:
        for tok in check_tokens:
            expected = KEYWORD_EXPECTED_SKILL.get(tok)
            if expected and expected != skill:
                return Classification(
                    "failure:misroute",
                    f"keyword {tok!r} implies skill={expected!r} but routed to skill={skill!r}",
                )

    # 5. skill-error
    outcome = recv.attrs.get("outcome") if recv else None
    if outcome in ERROR_OUTCOMES:
        return Classification("failure:skill-error", f"outcome={outcome!r}")

    # 6. tts-error
    if rec.has_tts_error:
        tts_span = rec.span("orch.tts.error")
        if tts_span and not tts_span.ok:
            return Classification("failure:tts-error", "orch.tts.error span not ok")

    # 7. success (or an unclassified failure caught by outcome==False with
    # no more specific signal -- surfaced as skill-error so it isn't
    # silently counted as a success).
    if recv is not None and recv.ok:
        return Classification("success", "orch.recv ok, no error signals")

    if recv is not None and not recv.ok:
        return Classification("failure:skill-error", "orch.recv not ok, no specific outcome recorded")

    return Classification("non_command", "no clear signal either way")
