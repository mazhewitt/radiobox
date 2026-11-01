"""Scoring for the prod-corpus ASR eval: compare a model's transcripts with
the human gold (asr_eval.read_gold) on the command the box would act on.

The wake strip mirrors crates/radiobox-orchestrator/src/wake_phrase.rs
`strip_wakeword` (fuzzy prefix table -> last match of the configured
pattern -> wake-only short utterance), so "jarvis stop." and "hey jarvis,
stop" score as the same command, exactly as prod would treat them.
"""
from __future__ import annotations

import re
from dataclasses import dataclass

# crates/radiobox-orchestrator/src/config.rs default wake strip pattern.
WAKE_PATTERN = re.compile(
    r"(\b(hey|hi|ok|okay|ay|may|my)\b[,.!?\s\-]+j\w+[,.!?\s\-]*)+"
    r"|^\s*-?\s*j\w+[,.!?\s\-]+"
    r"|^\s*-?\s*now\s+this\s+is[,.!?\s\-]+",
    re.IGNORECASE,
)
FUZZY_WAKE_PREFIXES = (
    ("the", "day", "job", "is"),
    ("your", "job", "is"),
    ("my", "job", "is"),
    ("thank", "you", "jarvis"),
    ("good", "job"),
    ("great", "jarvis"),
    ("job", "is"),
    ("javas",),
    ("javis",),
)
WAKE_ONLY_MAX_WORDS = 3
_WORD_RE = re.compile(r"[A-Za-z']+")


def strip_wakeword(transcript: str) -> str:
    """Return the command left after prod's wake strip ("" = wake only)."""
    tokens = [(m.group().lower(), m.span()) for m in _WORD_RE.finditer(transcript)]
    if tokens and all(c.isspace() or c == "-" for c in transcript[: tokens[0][1][0]]):
        for entry in FUZZY_WAKE_PREFIXES:
            if len(entry) <= len(tokens) and all(
                e == w for e, (w, _) in zip(entry, tokens)
            ):
                end = tokens[len(entry) - 1][1][1]
                return re.sub(r"^[^0-9A-Za-z]+", "", transcript[end:]).strip()
    matches = list(WAKE_PATTERN.finditer(transcript))
    if matches:
        return transcript[matches[-1].end():].strip()
    if 0 < len(tokens) <= WAKE_ONLY_MAX_WORDS and tokens[-1][0].startswith("j"):
        if not any(c.isalnum() for c in transcript[tokens[-1][1][1]:]):
            return ""
    return transcript.strip()


_NUMBERS = {
    "one": "1", "two": "2", "three": "3", "four": "4", "five": "5",
    "six": "6", "seven": "7", "eight": "8", "nine": "9", "ten": "10",
}
_TOKEN_RE = re.compile(r"[a-z0-9']+")


def normalise(text: str) -> str:
    """Case, punctuation and number-word canonicalisation, in house spelling
    ("radio 4", "6 music", "1xtra"). Spelling of names is NOT forgiven:
    "charlie xcx" is a different search than "charli xcx"."""
    tokens = [_NUMBERS.get(t, t) for t in _TOKEN_RE.findall(text.lower())]
    return re.sub(r"\b1 ?x?tra\b|\b1 extra\b", "1xtra", " ".join(tokens))


def command(transcript: str) -> str:
    return normalise(strip_wakeword(transcript or ""))


def wer(ref: str, hyp: str) -> float:
    r, h = ref.split(), hyp.split()
    if not r:
        return 0.0 if not h else 1.0
    prev = list(range(len(h) + 1))
    for i, rw in enumerate(r, 1):
        cur = [i] + [0] * len(h)
        for j, hw in enumerate(h, 1):
            cur[j] = min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (rw != hw))
        prev = cur
    return prev[-1] / len(r)


@dataclass
class ModelScore:
    n_commands: int = 0
    command_match: int = 0
    empty: int = 0
    wer_sum: float = 0.0
    n_media: int = 0
    media_nonempty: int = 0
    missing: int = 0

    @property
    def mean_wer(self) -> float:
        return self.wer_sum / self.n_commands if self.n_commands else 0.0


def score_model(gold: list[dict], hyps: dict[str, str]) -> ModelScore:
    """Score one model. Gold flag "ok" = a command to get right; "media" /
    "none" = nothing addressed to the box, where any command left after the
    wake strip is something the box would wrongly act on."""
    s = ModelScore()
    for g in gold:
        if g["clip"] not in hyps:
            s.missing += 1
            continue
        hyp = command(hyps[g["clip"]])
        if g["flag"] == "ok":
            ref = command(g["gold"])
            s.n_commands += 1
            s.command_match += hyp == ref
            s.empty += not hyp
            s.wer_sum += wer(ref, hyp)
        else:
            s.n_media += 1
            s.media_nonempty += bool(hyp)
    return s


def auto_label(gemini: str, partners: list[str]) -> str | None:
    """Gemini's transcript as an automatic gold label, or None to queue the
    clip for a human. Accepted only when it carries a wake phrase (agreeing
    models can't tell TV speech from a command) and at least one whisper
    partner yields the same command. On the 100-clip human gold this
    accepted 68 clips with one miss (chilli/chili)."""
    if not gemini or strip_wakeword(gemini).strip() == gemini.strip():
        return None
    target = command(gemini)
    return gemini if any(command(p) == target for p in partners) else None
