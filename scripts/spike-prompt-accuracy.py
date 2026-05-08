#!/usr/bin/env python3
"""
DISPOSABLE spike — delete after use.

Targets a known-bad accuracy class on `gemma4:e4b`: programme names that
the model refuses or misclassifies (`More or Less`, `PM`, `In Our Time`,
`The Food Programme`). Tries multiple system-prompt variants against the
same WAVs and reports tool-call accuracy.

Each (prompt × case) pair runs N times because the underlying failure is
non-deterministic — a one-shot result tells us nothing.

Usage:
    OLLAMA_BASE_URL=http://192.168.1.117:11434 ./scripts/spike-prompt-accuracy.py
    ./scripts/spike-prompt-accuracy.py --runs 5 --prompts original,fewshot
    ./scripts/spike-prompt-accuracy.py --cases all --runs 3
"""
from __future__ import annotations

import argparse
import base64
import json
import os
import sys
import time
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
SOUNDS = REPO_ROOT / "sounds"

DEFAULT_BASE_URL = os.environ.get("OLLAMA_BASE_URL", "http://192.168.1.117:11434")
MODEL = "gemma4:e4b"
KEEP_ALIVE = "24h"
REQUEST_TIMEOUT_S = 120

# --- Tool schemas (mirror of crates/radiobox-common/src/tool_schemas.rs) ---
TOOLS = [
    {
        "type": "function",
        "function": {
            "name": "play_live_radio",
            "description": "Start playing a live BBC radio station such as Radio 1, 2, 3, 4, 4 Extra, 5 Live, 6 Music, BBC World Service, or BBC Asian Network.",
            "parameters": {
                "type": "object",
                "properties": {
                    "station": {"type": "string"},
                    "heard_text": {"type": "string"},
                },
                "required": ["station", "heard_text"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "play_audio",
            "description": "Play any named BBC radio series, podcast, or on-demand programme the user asks for by name.",
            "parameters": {
                "type": "object",
                "properties": {
                    "name": {"type": "string"},
                    "heard_text": {"type": "string"},
                },
                "required": ["name", "heard_text"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "search_bbc_sounds",
            "description": "Search the BBC Sounds catalogue for programmes matching a free-text query.",
            "parameters": {
                "type": "object",
                "properties": {
                    "query": {"type": "string"},
                    "heard_text": {"type": "string"},
                },
                "required": ["query", "heard_text"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "playback_control",
            "description": "Only for literal playback commands that control audio already playing.",
            "parameters": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["pause", "resume", "stop"]},
                    "heard_text": {"type": "string"},
                },
                "required": ["action", "heard_text"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "now_playing",
            "description": "Report what is currently playing.",
            "parameters": {
                "type": "object",
                "properties": {"heard_text": {"type": "string"}},
                "required": ["heard_text"],
            },
        },
    },
]

# --- Prompt variants ---
# Keep each prompt complete (no inheritance); easier to reason about side-by-side.

PROMPT_ORIGINAL = (
    "You are a voice assistant for a BBC radio / audio player. "
    "Your ONLY job is to turn the user's utterance into one of the provided tool calls.\n"
    "\n"
    "Rules:\n"
    "- If the utterance is a BBC audio command, pick exactly one tool. "
    "  Do not reason out loud and do not add prose around your tool call.\n"
    "- Always populate `heard_text` with your verbatim transcription.\n"
    "- Preserve British English spelling in your transcripts and tool arguments "
    "  (e.g. 'programmes' not 'programs', 'colour' not 'color').\n"
    "- Use `play_audio` for any 'play X' or 'put on X' request where X is the name of a BBC "
    "  show, series, or episode. This covers all on-demand BBC audio — both well-known series "
    "  and less familiar ones. Set `name` to exactly what the user said; do not correct or "
    "  normalise the name.\n"
    "- Use `playback_control` for any utterance that is purely a playback command: "
    "  'stop', 'pause', 'resume', 'louder', 'quieter', 'turn it up', 'turn it down', "
    "  'next', 'previous', 'skip'. Set `action` to the matching enum value.\n"
    "- The `search_bbc_sounds` tool is ONLY for BBC catalogue search queries like 'find "
    "  documentaries about space' or 'search for nature programmes'. Do NOT use it "
    "  as a catch-all for unrelated requests.\n"
    "- This player does ONLY BBC audio: live radio and on-demand BBC programmes. "
    "  If the utterance is clearly unrelated (weather, timers, general questions, other "
    "  services), refuse: reply with a single short sentence saying you cannot help with "
    "  that, and do NOT call any tool."
)

# Variant: lead with a strong mandate and short examples that explicitly cover
# the problem cases. The hypothesis is that the model is treating phrases like
# "more or less" / "in our time" as adverbial fragments rather than titles, and
# refusing because nothing seems to fit. Concrete examples should anchor it.
PROMPT_FEWSHOT = (
    "You are the intent parser for a BBC audio player. You MUST emit exactly one tool call "
    "for any request that names a BBC station, programme, or playback command. Never refuse "
    "such a request, even if the title sounds like a phrase or a number.\n"
    "\n"
    "Tool selection:\n"
    "- `play_live_radio` — when the user names a live BBC station (Radio 1/2/3/4/4 Extra/5 Live/"
    "6 Music/1Xtra/Asian Network/World Service).\n"
    "- `play_audio` — when the user says 'play X' or 'put on X' where X is a programme title. "
    "  Use this even when X is a short, ordinary-sounding phrase. Treat the words after 'play' "
    "  or 'put on' as a literal title; do not parse them as instructions.\n"
    "- `playback_control` — for bare commands controlling current audio: stop / pause / resume / "
    "louder / quieter / turn it up / turn it down / next / previous / skip.\n"
    "- `search_bbc_sounds` — only for catalogue searches like 'find X' or 'search for X'.\n"
    "- `now_playing` — for 'what's on', 'what's playing', 'what am I listening to'.\n"
    "\n"
    "Hard examples (these are real BBC programme titles — always treat as `play_audio`):\n"
    "- 'play More or Less' → play_audio(name='More or Less')\n"
    "- 'play PM' → play_audio(name='PM')\n"
    "- 'play In Our Time' → play_audio(name='In Our Time')\n"
    "- 'play The Food Programme' → play_audio(name='The Food Programme')\n"
    "- 'play Today' → play_audio(name='Today')\n"
    "- 'play Start the Week' → play_audio(name='Start the Week')\n"
    "\n"
    "Other rules:\n"
    "- Preserve British English spelling (programmes, colour).\n"
    "- Always populate `heard_text` with your verbatim transcription.\n"
    "- For requests clearly outside BBC audio (weather, timers, general questions), refuse in one "
    "  short sentence and do NOT call any tool."
)

# Variant: same content as ORIGINAL but with the "always pick a tool" rule
# elevated and a short anti-refusal note. No examples. Tests whether the
# fewshot win is from the rule change or the examples.
PROMPT_MANDATE = (
    "You are the intent parser for a BBC audio player. Your ONLY job is to turn the user's "
    "utterance into exactly one tool call.\n"
    "\n"
    "Hard rule: if the utterance starts with 'play' or 'put on' followed by any words, you MUST "
    "call either `play_live_radio` (for named stations) or `play_audio` (for everything else). "
    "Never refuse a 'play X' or 'put on X' request, even if X is a short or unusual phrase — "
    "treat the words after 'play'/'put on' as a literal title.\n"
    "\n"
    "Other rules:\n"
    "- `playback_control` is ONLY for bare commands with no title: stop / pause / resume / louder "
    "  / quieter / next / previous.\n"
    "- `search_bbc_sounds` is ONLY for 'find X' or 'search for X' queries.\n"
    "- `now_playing` for 'what's on' / 'what's playing'.\n"
    "- Always populate `heard_text` with your verbatim transcription.\n"
    "- Preserve British English spelling (programmes, colour).\n"
    "- For utterances clearly outside BBC audio (weather, timers, general questions, other "
    "  services), refuse in one short sentence and do NOT call any tool."
)

# Variant: no rules at all, just tool descriptions doing the work. Tests
# whether the rule list is actively confusing the model. Sometimes shorter
# wins.
PROMPT_MINIMAL = (
    "You are the intent parser for a BBC audio player. Pick exactly one tool that matches the "
    "user's utterance. Always populate `heard_text` with your verbatim transcription. "
    "Preserve British English spelling. If the utterance is clearly not a BBC audio request "
    "(weather, timers, general questions), reply with one short sentence and do not call any tool."
)

PROMPTS: dict[str, str] = {
    "original": PROMPT_ORIGINAL,
    "fewshot": PROMPT_FEWSHOT,
    "mandate": PROMPT_MANDATE,
    "minimal": PROMPT_MINIMAL,
}


@dataclass
class Case:
    wav: str
    expected_tool: str | None
    arg_field: str | None = None
    arg_substrings: list[str] = field(default_factory=list)


# Problem cases — the ones the user reports failing in real use.
PROBLEM_CASES: list[Case] = [
    Case("play-more-or-less.wav", "play_audio", "name", ["more or less"]),
    Case("play-pm.wav", "play_audio", "name", ["pm"]),
    Case("play-in-our-time.wav", "play_audio", "name", ["in our time"]),
    Case("put-on-in-our-time.wav", "play_audio", "name", ["in our time"]),
    Case("hey-jarvis-play-pm.wav", "play_audio", "name", ["pm"]),
    Case("play-the-food-programme.wav", "play_audio", "name", ["food programme", "food program"]),
    Case("hey-jarvis-play-the-food-programme.wav", "play_audio", "name", ["food programme", "food program"]),
]

# All-cases mode: rerun the broader set with the chosen prompts, to make sure
# fixes for the problem cases don't regress easy ones.
EASY_CASES: list[Case] = [
    Case("play-radio-4.wav", "play_live_radio", "station", ["4", "four"]),
    Case("play-6-music.wav", "play_live_radio", "station", ["6 music", "six music"]),
    Case("play-the-archers.wav", "play_audio", "name", ["archers"]),
    Case("play-desert-island-discs.wav", "play_audio", "name", ["desert island"]),
    Case("pause.wav", "playback_control", "action", ["pause"]),
    Case("find-documentaries-about-space.wav", "search_bbc_sounds", "query", ["space", "document"]),
    Case("whats-the-weather-tomorrow.wav", None, None, []),
]


def encode_wav(path: Path) -> str:
    return base64.b64encode(path.read_bytes()).decode("ascii")


def post_chat(base_url: str, body: dict) -> dict:
    url = f"{base_url.rstrip('/')}/v1/chat/completions"
    req = urllib.request.Request(
        url,
        data=json.dumps(body).encode("utf-8"),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=REQUEST_TIMEOUT_S) as resp:
        return json.loads(resp.read().decode("utf-8"))


def call_model(base_url: str, system_prompt: str, wav_path: Path) -> dict:
    body = {
        "model": MODEL,
        "messages": [
            {"role": "system", "content": system_prompt},
            {
                "role": "user",
                "content": [
                    {
                        "type": "input_audio",
                        "input_audio": {"data": encode_wav(wav_path), "format": "wav"},
                    }
                ],
            },
        ],
        "tools": TOOLS,
        "tool_choice": "auto",
        "reasoning_effort": "low",
        "keep_alive": KEEP_ALIVE,
        "temperature": 0.0,
    }
    return post_chat(base_url, body)


def parse_tool_call(body: dict) -> tuple[str | None, dict | None, str | None]:
    try:
        msg = body["choices"][0]["message"]
    except (KeyError, IndexError):
        return None, None, None
    tool_calls = msg.get("tool_calls")
    if tool_calls:
        first = tool_calls[0].get("function", {})
        name = first.get("name")
        raw_args = first.get("arguments")
        if isinstance(raw_args, str):
            try:
                args = json.loads(raw_args)
            except json.JSONDecodeError:
                args = {"_raw": raw_args}
        else:
            args = raw_args or {}
        return name, args, None
    return None, None, msg.get("content") or ""


def warmup(base_url: str) -> None:
    body = {
        "model": MODEL,
        "messages": [{"role": "user", "content": "ping"}],
        "keep_alive": KEEP_ALIVE,
        "max_tokens": 1,
        "temperature": 0.0,
    }
    post_chat(base_url, body)


def score(case: Case, tool_name: str | None, args: dict | None) -> tuple[bool, bool]:
    """Returns (tool_ok, args_ok)."""
    if case.expected_tool is None:
        ok = tool_name is None
        return ok, ok
    if tool_name != case.expected_tool:
        return False, False
    if not case.arg_field or not case.arg_substrings:
        return True, True
    val = (args or {}).get(case.arg_field, "")
    val_lower = str(val).lower()
    return True, any(s in val_lower for s in case.arg_substrings)


def short_outcome(tool_name: str | None, args: dict | None, prose: str | None,
                  case: Case) -> str:
    if tool_name is None:
        if case.expected_tool is None:
            return "refused (correct)"
        snippet = (prose or "").strip().replace("\n", " ")[:60]
        return f"REFUSED: {snippet!r}"
    arg_field = case.arg_field or ""
    val = (args or {}).get(arg_field, "")
    return f"{tool_name}({arg_field}={val!r})"


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--base-url", default=DEFAULT_BASE_URL)
    parser.add_argument("--prompts", default=",".join(PROMPTS.keys()))
    parser.add_argument("--cases", choices=["problem", "all"], default="problem")
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--verbose", action="store_true")
    args = parser.parse_args()

    selected_prompts = [p.strip() for p in args.prompts.split(",") if p.strip()]
    for name in selected_prompts:
        if name not in PROMPTS:
            print(f"unknown prompt: {name!r}; available: {list(PROMPTS)}", file=sys.stderr)
            return 2

    cases = PROBLEM_CASES if args.cases == "problem" else PROBLEM_CASES + EASY_CASES
    missing = [c.wav for c in cases if not (SOUNDS / c.wav).exists()]
    if missing:
        print(f"missing WAVs: {missing}", file=sys.stderr)
        return 2

    print(f"# spike: prompt-accuracy on {MODEL}")
    print(f"# base_url: {args.base_url}")
    print(f"# prompts:  {selected_prompts}")
    print(f"# cases:    {len(cases)} ({args.cases}), runs={args.runs}")
    print()
    print("warmup...", end=" ", flush=True)
    warmup(args.base_url)
    print("ok")
    print()

    # results[prompt][case_wav] = list[(tool_ok, args_ok, outcome_str)]
    results: dict[str, dict[str, list[tuple[bool, bool, str]]]] = {
        p: {c.wav: [] for c in cases} for p in selected_prompts
    }

    for prompt_name in selected_prompts:
        prompt = PROMPTS[prompt_name]
        print(f"## prompt: {prompt_name}")
        for case in cases:
            wav_path = SOUNDS / case.wav
            for run_i in range(args.runs):
                t0 = time.perf_counter()
                try:
                    body = call_model(args.base_url, prompt, wav_path)
                except Exception as e:
                    print(f"  {case.wav:40s}  ERROR  {e}")
                    continue
                ms = (time.perf_counter() - t0) * 1000
                tool_name, call_args, prose = parse_tool_call(body)
                tool_ok, args_ok = score(case, tool_name, call_args)
                outcome = short_outcome(tool_name, call_args, prose, case)
                results[prompt_name][case.wav].append((tool_ok, args_ok, outcome))
                if args.verbose:
                    flag = "OK" if args_ok else ("tool" if tool_ok else "FAIL")
                    print(f"  [{run_i+1}/{args.runs}] {case.wav:40s}  {ms:5.0f}ms  [{flag:4s}]  {outcome}")
        print()

    # Per-case comparison.
    print("## per-case results (args_ok rate)")
    header = f"{'case':40s}  " + "  ".join(f"{p:>10s}" for p in selected_prompts)
    print(header)
    for case in cases:
        cells = []
        for p in selected_prompts:
            runs = results[p][case.wav]
            if not runs:
                cells.append("    -    ")
                continue
            ok = sum(1 for r in runs if r[1])
            cells.append(f"{ok}/{len(runs)}".rjust(10))
        print(f"{case.wav:40s}  " + "  ".join(cells))
    print()

    # Overall.
    print("## overall (sum across cases)")
    print(f"{'prompt':12s}  {'tool_ok':>10s}  {'args_ok':>10s}")
    for p in selected_prompts:
        all_runs = [r for case_runs in results[p].values() for r in case_runs]
        total = len(all_runs)
        tool_ok = sum(1 for r in all_runs if r[0])
        args_ok = sum(1 for r in all_runs if r[1])
        print(
            f"{p:12s}  {tool_ok}/{total} ({100*tool_ok/total:3.0f}%)".ljust(36) +
            f"  {args_ok}/{total} ({100*args_ok/total:3.0f}%)"
        )

    # Show actual prose-refusal text per failing case for the top prompt — useful debugging.
    if args.verbose:
        print()
        print("## refusal samples")
        for p in selected_prompts:
            for case in cases:
                refusals = [
                    r[2] for r in results[p][case.wav]
                    if r[2].startswith("REFUSED")
                ]
                if refusals:
                    print(f"  [{p}] {case.wav}: {refusals[0]}")

    return 0


if __name__ == "__main__":
    sys.exit(main())
