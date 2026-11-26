#!/usr/bin/env python3
"""Capture the Kev ranker fixture (openspec/changes/kev-ranker, design D8).

Sends the spike's 22 ranker queries, each in 4 candidate orders, to a real Kev
server, in exactly the request shape the Rust client sends (design D2), and
writes one JSON file per call to
crates/radiobox-voice/tests/fixtures/kev-ranker/. `make test-local` replays
these files; nothing in the test gate talks to Kev.

    python3 scripts/kev_ranker_fixture.py http://127.0.0.1:8009

The files are generated only. Never hand-edit them: regenerate, read the diff.

Each file holds:
  request_body  the exact bytes that were posted. The Rust client's request
                must equal this string, which pins the option order.
  request       the same request, parsed, for reading.
  response      Kev's reply, unchanged.
  query, candidates, accept, src, case, order
                the spike case the call came from. `accept` lists the right
                outcomes; "none" means a refusal is right.

The script refuses to write anything unless the server reports the pinned
temperature: the thresholds are cut on probabilities served at that value.
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import random
import sys
import urllib.request
from datetime import date
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
CASES_PY = REPO_ROOT / ".scratch/kev-decision-model/spike/cases.py"
OUT_DIR = REPO_ROOT / "crates/radiobox-voice/tests/fixtures/kev-ranker"

MODEL = "kev-latest"
QUESTION_ID = "r"
INSTRUCTIONS = (
    "Which BBC programme title genuinely matches what the user asked for? "
    "A wrong programme is worse than none."
)
NONE_KEY = "none"
NONE_DESC = "None of the listed titles genuinely matches what the user asked for"
PINNED_TEMPERATURE = 2.41
TEMPERATURE_TOLERANCE = 0.01
ORDERS_PER_CASE = 4


def load_ranker_cases() -> list[dict]:
    spec = importlib.util.spec_from_file_location("kev_spike_cases", CASES_PY)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.RANKER


def orders(titles: list[str], n: int, seed: int) -> list[list[str]]:
    """The spike's candidate orders (run_spike.py `orders`): as given, reversed,
    then seeded shuffles. Kept identical so the rows can be compared with the
    spike's."""
    rng = random.Random(seed)
    out = [list(titles), list(reversed(titles))]
    while len(out) < n:
        o = list(titles)
        rng.shuffle(o)
        if o not in out:
            out.append(o)
        if len(titles) <= 3 and len(out) >= 6:
            break
    return out[:n]


def unique_titles(titles: list[str]) -> list[str]:
    """Design D2: titles are option keys, so keep the first of any that are
    equal after trim + lowercase."""
    seen: set[str] = set()
    out = []
    for t in titles:
        key = t.strip().lower()
        if key not in seen:
            seen.add(key)
            out.append(t)
    return out


def build_request(query: str, titles: list[str]) -> dict:
    """Key order is part of the contract: model, state, questions; then type,
    instructions, criteria; titles in the given order; `none` last."""
    criteria: dict[str, str | None] = {t: None for t in unique_titles(titles)}
    criteria[NONE_KEY] = NONE_DESC
    return {
        "model": MODEL,
        "state": f'The user asked to play: "{query}"',
        "questions": {
            QUESTION_ID: {
                "type": "choice",
                "instructions": INSTRUCTIONS,
                "criteria": criteria,
            }
        },
    }


def encode(request: dict) -> str:
    """Compact JSON, insertion order, non-ASCII left as UTF-8: what serde_json
    writes for the same structure."""
    return json.dumps(request, separators=(",", ":"), ensure_ascii=False)


def http_json(url: str, body: str | None = None) -> dict:
    data = body.encode("utf-8") if body is not None else None
    req = urllib.request.Request(url, data=data, headers={"content-type": "application/json"})
    with urllib.request.urlopen(req, timeout=60) as resp:
        return json.loads(resp.read().decode("utf-8"))


def served_card(kev_url: str) -> dict:
    return http_json(f"{kev_url}/v1/models")["models"][0]


def outcome(row: dict) -> str:
    choice = row["response"]["answers"][QUESTION_ID]["choice"]
    if choice in row["accept"]:
        return "right"
    return "false_refusal" if choice == NONE_KEY else "wrong_play"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("kev_url", help="e.g. http://127.0.0.1:8009")
    ap.add_argument("--out", type=Path, default=OUT_DIR)
    ap.add_argument("--check", action="store_true", help="capture and summarise, write nothing")
    args = ap.parse_args()
    kev_url = args.kev_url.rstrip("/")

    card = served_card(kev_url)
    temperature = float(card["temperature"])
    if abs(temperature - PINNED_TEMPERATURE) > TEMPERATURE_TOLERANCE:
        print(
            f"refusing to capture: Kev serves at temperature {temperature}, "
            f"the fixture is pinned to {PINNED_TEMPERATURE}",
            file=sys.stderr,
        )
        return 2

    rows = []
    for ci, case in enumerate(load_ranker_cases()):
        for oi, order in enumerate(orders(case["cands"], ORDERS_PER_CASE, ci)):
            request = build_request(case["q"], order)
            body = encode(request)
            rows.append(
                {
                    "case": ci,
                    "order": oi,
                    "query": case["q"],
                    "candidates": order,
                    "accept": case["accept"],
                    "src": case["src"],
                    "request_body": body,
                    "request": request,
                    "response": http_json(f"{kev_url}/v1/systemone", body),
                }
            )

    counts = {"right": 0, "wrong_play": 0, "false_refusal": 0}
    for row in rows:
        counts[outcome(row)] += 1
    must_refuse = [r for r in rows if r["accept"] == [NONE_KEY]]
    refused = sum(r["response"]["answers"][QUESTION_ID]["choice"] == NONE_KEY for r in must_refuse)
    print(
        f"{len(rows)} calls: {counts['right']} right, {counts['wrong_play']} wrong plays, "
        f"{counts['false_refusal']} false refusals; must-refuse refused {refused}/{len(must_refuse)}"
    )
    if args.check:
        return 0

    args.out.mkdir(parents=True, exist_ok=True)
    for stale in args.out.glob("case*.json"):
        stale.unlink()
    for row in rows:
        path = args.out / f"case{row['case']:02d}-order{row['order']}.json"
        path.write_text(json.dumps(row, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    meta = {
        "captured_at": date.today().isoformat(),
        "rows": len(rows),
        "summary": {**counts, "must_refuse": len(must_refuse), "must_refuse_refused": refused},
        "served": {k: card.get(k) for k in ("name", "run", "base", "lora", "backend", "dtype", "temperature")},
    }
    (args.out / "_meta.json").write_text(json.dumps(meta, indent=2) + "\n", encoding="utf-8")
    print(f"wrote {len(rows)} files and _meta.json to {args.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
