#!/usr/bin/env python3
"""Spike 01 eval runner (.scratch/voice-help).

Mode A — classification: prod aggregator prompt + 19 prod tools + candidate
`help` tool/fragment; measures topic/subtopic accuracy and turn-stealing.
Mode B — grounded compose: chat_text-style call (no tools, think:false,
num_predict 120, temp 0) over the authored timer help doc; measures
closed-loop fidelity by re-parsing every taught phrasing through the REAL
prod extractor surface (no help tool).

Request shapes replicate crates/radiobox-voice/src/ollama.rs `chat` /
`chat_text` byte-for-byte where it matters (think, temperature, keep_alive,
num_predict).

Usage: python3 run_eval.py [--mode a|b|both] [--repeat N] [--base URL]
"""

import argparse
import json
import re
import statistics
import sys
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).parent
MODEL = "gemma4:e4b-nvfp4"
KEEP_ALIVE = "24h"  # prod value (types.rs:43); nondeterminism caveat noted in RESULTS
DEADLINE_SECS = 10  # prod RADIOBOX_INTENT_LLM_DEADLINE_SECS default


def post(base, body, timeout=60):
    req = urllib.request.Request(
        f"{base}/api/chat",
        data=json.dumps(body).encode(),
        headers={"Content-Type": "application/json"},
    )
    t0 = time.monotonic()
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        out = json.loads(resp.read())
    return out, (time.monotonic() - t0) * 1000.0


def chat_tools(base, system_prompt, tools, utt):
    """Mirror ollama::chat (ollama.rs:74-87)."""
    body = {
        "model": MODEL,
        "messages": [
            {"role": "system", "content": system_prompt},
            {"role": "user", "content": utt},
        ],
        "tools": tools,
        "stream": False,
        "think": False,  # ollama::AGGREGATOR_THINK
        "keep_alive": KEEP_ALIVE,
        "options": {"temperature": 0.0},
    }
    out, ms = post(base, body)
    calls = out.get("message", {}).get("tool_calls") or []
    if not calls:
        return {"tool": "(no tool call)", "args": {}, "ms": ms,
                "content": out.get("message", {}).get("content", "")}
    fn = calls[0].get("function", {})
    return {"tool": fn.get("name"), "args": fn.get("arguments", {}), "ms": ms}


def chat_text(base, system_prompt, utt):
    """Mirror ollama::chat_text (ollama.rs:120-138), temp 0 per issue 03."""
    body = {
        "model": MODEL,
        "messages": [
            {"role": "system", "content": system_prompt},
            {"role": "user", "content": utt},
        ],
        "stream": False,
        "think": False,
        "options": {"num_predict": 120, "temperature": 0.0},
        "keep_alive": KEEP_ALIVE,
    }
    out, ms = post(base, body)
    return out.get("message", {}).get("content", ""), ms


def warmup(base):
    body = {"model": MODEL, "messages": [{"role": "user", "content": "hi"}],
            "stream": False, "think": False, "keep_alive": KEEP_ALIVE,
            "options": {"num_predict": 1, "temperature": 0.0}}
    post(base, body, timeout=300)


def load_inputs():
    prod = json.loads((HERE / "prod_prompt.json").read_text())
    frag = json.loads((HERE / "help_fragment.json").read_text())
    cases = json.loads((HERE / "cases.json").read_text())
    doc = (HERE / "timer_help_doc.md").read_text()
    return prod, frag, cases, doc


def prompt_with_help(prod, frag):
    """Insert the help fragment before SHARED_FOOTER, as LlmAggregate would."""
    marker = "\n\nCritical disambiguation:"
    sp = prod["system_prompt"]
    assert marker in sp, "SHARED_FOOTER marker not found in dumped prompt"
    head, tail = sp.split(marker, 1)
    return head + "\n\n" + frag["fragment"] + marker + tail


def norm(s):
    """Whitespace-fold + lowercase — doc phrases can wrap across lines."""
    return re.sub(r"\s+", " ", s).strip().lower()


def doc_phrase_map(doc):
    """'phrase' [tool] pairs from the authored doc (teachable section only —
    the authoring note quotes known-bad phrasings that must not count)."""
    teachable = doc.split("## basics", 1)[1].split("(Authoring note", 1)[0]
    return {norm(m.group(1)): m.group(2)
            for m in re.finditer(r"'([^']+)'\s*\[([a-z_]+)\]", teachable)}


def doc_for_prompt(doc):
    """Strip preamble + [tool] markers; convert taught phrases to double quotes."""
    body = doc.split("## basics", 1)[1].split("(Authoring note", 1)[0]
    body = "## basics" + body
    body = re.sub(r"'([^']+)'\s*\[[a-z_]+\]", r'"\1"', body)
    return body


def run_mode_a(base, prod, frag, cases, repeat):
    sp = prompt_with_help(prod, frag)
    tools = prod["tools"] + [frag["tool"]]
    rows = []
    for rep in range(repeat):
        for c in cases["mode_a"]:
            r = chat_tools(base, sp, tools, c["utt"])
            row = {**c, "rep": rep, "got_tool": r["tool"],
                   "got_topic": r["args"].get("topic"),
                   "got_subtopic": r["args"].get("subtopic"),
                   "ms": round(r["ms"], 1)}
            if c["expect_tool"] == "help":
                tool_ok = r["tool"] == "help"
                topic_ok = tool_ok and (
                    (c.get("expect_topic") is None and not r["args"].get("topic"))
                    or r["args"].get("topic") == c.get("expect_topic"))
                sub_ok = tool_ok and (
                    c.get("expect_subtopic") in (None, "any")
                    or r["args"].get("subtopic") == c.get("expect_subtopic"))
                row["pass"] = tool_ok and topic_ok and sub_ok
                row["action_misfire"] = (not tool_ok) and r["tool"] != "(no tool call)"
            else:  # negative control
                row["pass"] = r["tool"] == c["expect_tool"]
                row["turn_stolen"] = r["tool"] == "help"
            rows.append(row)
            print(f"A[{rep}] {c['utt']!r:60} -> {r['tool']}"
                  f"({r['args'].get('topic')},{r['args'].get('subtopic')})"
                  f" {row['pass'] and 'PASS' or 'FAIL'} {row['ms']:.0f}ms",
                  file=sys.stderr)
    (HERE / "results_mode_a.json").write_text(json.dumps(rows, indent=2))
    return rows


def run_mode_b(base, prod, cases, doc):
    phrase_map = doc_phrase_map(doc)
    compose_sys = (
        "You are the help voice of a household voice assistant called Jarvis. "
        "Answer the user's question about timers using ONLY the information in "
        "the help document below. Rules: at most 2 short spoken sentences; any "
        "phrasing you teach the user to say MUST be copied verbatim from the "
        "document and wrapped in double quotes; never invent capabilities or "
        "phrasings not in the document; if the document does not answer the "
        "question, briefly say so and mention the closest thing it does cover. "
        "Plain prose only — no markdown, no lists, no code fences.\n\n"
        "HELP DOCUMENT:\n" + doc_for_prompt(doc)
    )
    # Closed-loop replay uses the REAL prod surface: no help tool.
    replay_sp, replay_tools = prod["system_prompt"], prod["tools"]
    rows = []
    for c in cases["mode_b"]:
        answer, ms = chat_text(base, compose_sys, c["utt"])
        taught = re.findall(r'"([^"]+)"', answer)
        checks = []
        for ph in taught:
            in_doc = norm(ph) in phrase_map
            expected = phrase_map.get(norm(ph))
            r = chat_tools(base, replay_sp, replay_tools, ph)
            checks.append({
                "phrase": ph, "in_doc": in_doc, "expected_tool": expected,
                "reparsed_tool": r["tool"],
                "ok": in_doc and r["tool"] == expected,
            })
        fenced = "```" in answer or answer.strip().startswith("{")
        rows.append({
            "utt": c["utt"], "answer": answer, "ms": round(ms, 1),
            "over_deadline": ms > DEADLINE_SECS * 1000,
            "fenced_or_json": fenced,
            "taught": checks,
            "fidelity_ok": all(ch["ok"] for ch in checks),
        })
        print(f"B {c['utt']!r:55} {ms:.0f}ms taught={len(checks)} "
              f"fid={'OK' if rows[-1]['fidelity_ok'] else 'FAIL'}\n   {answer!r}",
              file=sys.stderr)
    (HERE / "results_mode_b.json").write_text(json.dumps(rows, indent=2))
    return rows


def summarise(a_rows, b_rows):
    out = {}
    if a_rows:
        helps = [r for r in a_rows if r["expect_tool"] == "help"]
        negs = [r for r in a_rows if r["expect_tool"] != "help"]
        out["mode_a"] = {
            "help_cases": len(helps),
            "help_pass": sum(r["pass"] for r in helps),
            "action_misfires": sum(r.get("action_misfire", False) for r in helps),
            "negatives": len(negs),
            "negatives_pass": sum(r["pass"] for r in negs),
            "turn_stolen": sum(r.get("turn_stolen", False) for r in negs),
            "ms_p50": round(statistics.median(r["ms"] for r in a_rows)),
            "ms_max": round(max(r["ms"] for r in a_rows)),
        }
    if b_rows:
        lats = sorted(r["ms"] for r in b_rows)
        out["mode_b"] = {
            "cases": len(b_rows),
            "fidelity_pass": sum(r["fidelity_ok"] for r in b_rows),
            "fenced": sum(r["fenced_or_json"] for r in b_rows),
            "over_deadline": sum(r["over_deadline"] for r in b_rows),
            "ms_p50": round(lats[len(lats) // 2]),
            "ms_p95": round(lats[max(0, int(len(lats) * 0.95) - 1)]),
            "ms_max": round(lats[-1]),
        }
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--mode", choices=["a", "b", "both"], default="both")
    ap.add_argument("--repeat", type=int, default=1, help="Mode A repeats (stability)")
    ap.add_argument("--base", default="http://localhost:11434")
    args = ap.parse_args()

    prod, frag, cases, doc = load_inputs()
    print("warming model...", file=sys.stderr)
    warmup(args.base)

    a_rows = b_rows = []
    if args.mode in ("a", "both"):
        a_rows = run_mode_a(args.base, prod, frag, cases, args.repeat)
    if args.mode in ("b", "both"):
        b_rows = run_mode_b(args.base, prod, cases, doc)

    summary = summarise(a_rows, b_rows)
    (HERE / "summary.json").write_text(json.dumps(summary, indent=2))
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
