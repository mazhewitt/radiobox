#!/usr/bin/env python3
"""
DISPOSABLE spike — delete after use.

Hits Ollama's OpenAI-compat endpoint with the same system prompt + tool
schema the orchestrator uses, runs a fixed set of WAVs through each candidate
model, and reports latency + tool-call accuracy.

Goal: pick the lowest-latency model that still gets the easy cases right,
to inform the next-lever decision (closed-set fast path vs smaller voice
model).

Usage:
    OLLAMA_BASE_URL=http://192.168.1.117:11434 ./scripts/spike-voice-models.py
    OLLAMA_BASE_URL=http://127.0.0.1:11434     ./scripts/spike-voice-models.py
    ./scripts/spike-voice-models.py --models gemma4:latest,gemma4:e4b,gemma4:e2b --runs 3
"""
from __future__ import annotations

import argparse
import base64
import json
import os
import statistics
import sys
import time
import urllib.error
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
SOUNDS = REPO_ROOT / "sounds"

DEFAULT_BASE_URL = os.environ.get("OLLAMA_BASE_URL", "http://192.168.1.117:11434")
DEFAULT_MODELS = ["gemma4:latest", "gemma4:e4b", "gemma4:e2b"]
KEEP_ALIVE = "24h"
REQUEST_TIMEOUT_S = 120

# --- Mirror of crates/radiobox-voice/src/lib.rs SYSTEM_PROMPT ---
SYSTEM_PROMPT = (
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

# --- Mirror of crates/radiobox-common/src/tool_schemas.rs::tool_definitions() ---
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


@dataclass
class Case:
    wav: str
    expected_tool: str | None  # None means a refusal (no tool call) is expected
    arg_field: str | None = None
    arg_substrings: list[str] = field(default_factory=list)  # any-of match, lower-cased


# Cases hand-picked to exercise each tool. Skips louder/next/quieter because
# the playback_control action enum has no entry for them — not a fair test.
CASES: list[Case] = [
    # live radio
    Case("play-radio-1.wav", "play_live_radio", "station", ["1", "one"]),
    Case("play-radio-2.wav", "play_live_radio", "station", ["2", "two"]),
    Case("play-radio-3.wav", "play_live_radio", "station", ["3", "three"]),
    Case("play-radio-4.wav", "play_live_radio", "station", ["4", "four"]),
    Case("play-radio-4-extra.wav", "play_live_radio", "station", ["4 extra", "four extra"]),
    Case("play-5-live.wav", "play_live_radio", "station", ["5", "five"]),
    Case("play-6-music.wav", "play_live_radio", "station", ["6 music", "six music"]),
    Case("play-1xtra.wav", "play_live_radio", "station", ["1xtra", "1 xtra", "one xtra"]),
    Case("play-asian-network.wav", "play_live_radio", "station", ["asian"]),
    Case("play-world-service.wav", "play_live_radio", "station", ["world"]),
    Case("can-you-put-on-radio-4.wav", "play_live_radio", "station", ["4", "four"]),
    Case("i-want-to-listen-to-6-music.wav", "play_live_radio", "station", ["6 music", "six music"]),
    # on-demand programmes
    Case("play-desert-island-discs.wav", "play_audio", "name", ["desert island"]),
    Case("play-in-our-time.wav", "play_audio", "name", ["in our time"]),
    Case("play-the-archers.wav", "play_audio", "name", ["archers"]),
    Case("play-today.wav", "play_audio", "name", ["today"]),
    Case("play-womens-hour.wav", "play_audio", "name", ["woman", "women"]),
    Case("play-more-or-less.wav", "play_audio", "name", ["more or less"]),
    Case("play-from-our-own-correspondent.wav", "play_audio", "name", ["correspondent"]),
    Case("play-start-the-week.wav", "play_audio", "name", ["start the week"]),
    Case("put-on-in-our-time.wav", "play_audio", "name", ["in our time"]),
    # search
    Case("find-documentaries-about-space.wav", "search_bbc_sounds", "query", ["space", "document"]),
    # playback control
    Case("pause.wav", "playback_control", "action", ["pause"]),
    # refusal
    Case("whats-the-weather-tomorrow.wav", None, None, []),
]


def encode_wav(path: Path) -> str:
    return base64.b64encode(path.read_bytes()).decode("ascii")


def post_chat(base_url: str, body: dict) -> tuple[int, dict]:
    url = f"{base_url.rstrip('/')}/v1/chat/completions"
    req = urllib.request.Request(
        url,
        data=json.dumps(body).encode("utf-8"),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=REQUEST_TIMEOUT_S) as resp:
        return resp.status, json.loads(resp.read().decode("utf-8"))


def call_model(base_url: str, model: str, wav_path: Path) -> tuple[float, dict]:
    body = {
        "model": model,
        "messages": [
            {"role": "system", "content": SYSTEM_PROMPT},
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
    t0 = time.perf_counter()
    status, body = post_chat(base_url, body)
    elapsed_ms = (time.perf_counter() - t0) * 1000.0
    if status != 200:
        raise RuntimeError(f"http {status}: {body}")
    return elapsed_ms, body


def parse_tool_call(body: dict) -> tuple[str | None, dict | None, str | None]:
    """Returns (tool_name, args, prose_reply). At most one of tool_name and prose_reply is set."""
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
    prose = msg.get("content") or ""
    return None, None, prose


def warmup(base_url: str, model: str) -> float:
    body = {
        "model": model,
        "messages": [{"role": "user", "content": "ping"}],
        "keep_alive": KEEP_ALIVE,
        "max_tokens": 1,
        "temperature": 0.0,
    }
    t0 = time.perf_counter()
    status, _ = post_chat(base_url, body)
    if status != 200:
        raise RuntimeError(f"warmup failed: {status}")
    return (time.perf_counter() - t0) * 1000.0


def score_case(case: Case, tool_name: str | None, args: dict | None) -> tuple[bool, bool, str]:
    """Returns (tool_ok, args_ok, note). args_ok is True iff tool_ok AND any expected substring matches."""
    if case.expected_tool is None:
        # Refusal: success iff no tool call.
        return tool_name is None, tool_name is None, "refusal" if tool_name is None else f"called {tool_name}"
    if tool_name != case.expected_tool:
        return False, False, f"got {tool_name or 'no-tool'}"
    if not case.arg_field or not case.arg_substrings:
        return True, True, "tool ok"
    val = (args or {}).get(case.arg_field, "")
    val_lower = str(val).lower()
    if any(s in val_lower for s in case.arg_substrings):
        return True, True, f'{case.arg_field}={val!r}'
    return True, False, f'{case.arg_field}={val!r} (no match)'


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--base-url", default=DEFAULT_BASE_URL)
    parser.add_argument("--models", default=",".join(DEFAULT_MODELS),
                        help="comma-separated model names")
    parser.add_argument("--runs", type=int, default=1,
                        help="how many times to run each WAV per model (warm-only)")
    parser.add_argument("--limit", type=int, default=0,
                        help="if >0, only run the first N cases (for quick smoke)")
    parser.add_argument("--verbose", action="store_true")
    args = parser.parse_args()

    models = [m.strip() for m in args.models.split(",") if m.strip()]
    cases = CASES[: args.limit] if args.limit else CASES

    missing = [c.wav for c in cases if not (SOUNDS / c.wav).exists()]
    if missing:
        print(f"ERROR: missing WAVs: {missing}", file=sys.stderr)
        return 2

    print(f"# spike: voice model latency + accuracy")
    print(f"# base_url: {args.base_url}")
    print(f"# models:   {models}")
    print(f"# cases:    {len(cases)} (runs={args.runs})")
    print()

    results: dict[str, dict] = {}

    for model in models:
        print(f"## {model}")
        try:
            warm_ms = warmup(args.base_url, model)
            print(f"warmup: {warm_ms:.0f} ms")
        except Exception as e:
            print(f"warmup FAILED: {e}")
            print()
            continue

        latencies: list[float] = []
        tool_ok_count = 0
        args_ok_count = 0
        total = 0
        per_case_rows: list[str] = []

        for case in cases:
            wav_path = SOUNDS / case.wav
            for run in range(args.runs):
                total += 1
                try:
                    elapsed_ms, body = call_model(args.base_url, model, wav_path)
                except Exception as e:
                    per_case_rows.append(f"  {case.wav:40s}  ERROR  {e}")
                    continue
                tool_name, call_args, _prose = parse_tool_call(body)
                tool_ok, args_ok, note = score_case(case, tool_name, call_args)
                tool_ok_count += int(tool_ok)
                args_ok_count += int(args_ok)
                latencies.append(elapsed_ms)
                marker = "OK" if args_ok else ("tool" if tool_ok else "FAIL")
                per_case_rows.append(
                    f"  {case.wav:40s}  {elapsed_ms:6.0f} ms  [{marker:4s}]  {note}"
                )

        if args.verbose:
            for row in per_case_rows:
                print(row)

        if latencies:
            p50 = statistics.median(latencies)
            mean = statistics.mean(latencies)
            p_min, p_max = min(latencies), max(latencies)
            print(
                f"latency:   min {p_min:.0f}  p50 {p50:.0f}  mean {mean:.0f}  max {p_max:.0f}  ms  (n={len(latencies)})"
            )
        print(f"tool_ok:   {tool_ok_count}/{total} ({100*tool_ok_count/total:.0f}%)")
        print(f"args_ok:   {args_ok_count}/{total} ({100*args_ok_count/total:.0f}%)")
        print()

        results[model] = {
            "latencies": latencies,
            "tool_ok": tool_ok_count,
            "args_ok": args_ok_count,
            "total": total,
        }

    print("## summary")
    print(f"{'model':24s}  {'p50_ms':>8s}  {'mean_ms':>8s}  {'tool_ok':>9s}  {'args_ok':>9s}")
    for model, r in results.items():
        if not r["latencies"]:
            print(f"{model:24s}  {'-':>8s}  {'-':>8s}  {'-':>9s}  {'-':>9s}")
            continue
        p50 = statistics.median(r["latencies"])
        mean = statistics.mean(r["latencies"])
        print(
            f"{model:24s}  {p50:8.0f}  {mean:8.0f}  "
            f"{r['tool_ok']:>4d}/{r['total']:<4d}  {r['args_ok']:>4d}/{r['total']:<4d}"
        )

    return 0


if __name__ == "__main__":
    sys.exit(main())
