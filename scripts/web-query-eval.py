#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["anthropic"]
# ///
"""Web-query provider eval: Claude vs Gemini, answer quality and speed.

Design: .scratch/gemini-web-query-skill/02-provider-eval.md

    uv run scripts/web-query-eval.py probe            # one search + one no-search call per arm
    uv run scripts/web-query-eval.py truth            # write truth.csv to fill in BEFORE the run
    uv run scripts/web-query-eval.py run --pass 1     # also passes 2 and 3, an hour or more apart
    uv run scripts/web-query-eval.py sheet            # blind grading sheet from pass 1
    uv run scripts/web-query-eval.py report           # tables, after grading.csv is filled in

Keys and location come from SOPS, like every other Radiobox secret (deploy/ansible/SOPS.md):
`anthropic_api_key`, `gemini_api_key`, `radiobox_home_town` and `radiobox_home_canton` in
deploy/ansible/inventory/group_vars/pi.sops.yml (--secrets to use another file). Add them with
`sops deploy/ansible/inventory/group_vars/pi.sops.yml`. Environment variables are not read.
Results go to --out (default ~/.local/share/radiobox/web-query-eval), outside the repo,
because answers to the local questions name the town.

Only the Claude client needs a dependency (the `anthropic` SDK, imported lazily), so the
offline tests in scripts/tests/test_web_query_eval.py run under plain python3.
"""
import argparse
import csv
import datetime
import http.client
import json
import random
import re
import subprocess
import sys
import time
from pathlib import Path

ARMS = {
    "C-opus-low": {"provider": "claude", "model": "claude-opus-5-5", "effort": "low"},
    "C-sonnet-med": {"provider": "claude", "model": "claude-sonnet-5-5", "effort": "medium"},
    "C-sonnet-low": {"provider": "claude", "model": "claude-sonnet-5-5", "effort": "low"},
    "C-haiku-med": {"provider": "claude", "model": "claude-haiku-5-5", "effort": "medium"},
    "G-carbon-low": {"provider": "gemini", "model": "gemini-4-carbon", "effort": "low"},
    "G-hydrogen-med": {"provider": "gemini", "model": "gemini-4-hydrogen", "effort": "medium"},
}
PAIRS = [("C-opus-low", "C-sonnet-med"), ("C-sonnet-low", "C-haiku-med"),
         ("G-carbon-low", "G-hydrogen-med")]
# USD per million tokens (input, output) and per search; Anthropic pricing page, 2026-11-15.
CLAUDE_PRICES = {"claude-opus-5-5": (4.0, 20.0), "claude-sonnet-5-5": (2.0, 10.0),
                 "claude-haiku-5-5": (0.10, 0.50)}
CLAUDE_SEARCH_USD = 0.01
MAX_OUTPUT_TOKENS = 1024  # thinking tokens count against it; the proposal's 120 would truncate
CALL_TIMEOUT_S = 30.0     # well past the 6 s budget, so slow calls are measured, not cut
BUDGET_S = 6.0            # design D4
P95_LIMIT_S = 5.0         # decision rule 1
OVER_BUDGET_SHARE = 0.05  # decision rule 1
GRADES = {"c": "correct", "p": "partly", "w": "wrong", "d": "declined"}
QUESTIONS_FILE = Path(__file__).with_name("web-query-eval-questions.json")
DEFAULT_OUT = Path.home() / ".local/share/radiobox/web-query-eval"
SECRETS_FILE = Path(__file__).resolve().parent.parent / "deploy/ansible/inventory/group_vars/pi.sops.yml"
SECRET_KEYS = {"anthropic": "anthropic_api_key", "gemini": "gemini_api_key",
               "town": "radiobox_home_town", "canton": "radiobox_home_canton"}

ANSWER_RULE = (
    "You answer questions for a voice assistant in a family kitchen; your reply is spoken aloud. "
    "Reply with at most two short sentences, in English, with no lists, markdown or URLs. "
    "Search the web for anything local, current, or about a specific place, business or person. "
    "Answer stable general knowledge directly. "
    "If you cannot find or know the answer, say so in one sentence."
)


def sops_extract(path, key, run=subprocess.run):
    """One value from a SOPS file, or None when the key is not in it. Only the named key
    is decrypted into this process; the rest of the file is never read out."""
    try:
        proc = run(["sops", "-d", "--extract", f'["{key}"]', str(path)],
                   capture_output=True, text=True)
    except FileNotFoundError:
        raise SystemExit("sops is not on PATH (brew install sops age; see deploy/ansible/SOPS.md)")
    if proc.returncode != 0:
        if "not found" in proc.stderr:
            return None
        raise SystemExit(f"sops could not read {path}: {proc.stderr.strip()[:200]}")
    return proc.stdout.strip() or None


def load_secrets(path=SECRETS_FILE, extract=sops_extract):
    return {name: extract(path, key) for name, key in SECRET_KEYS.items()}


def load_questions(path=QUESTIONS_FILE):
    return json.loads(Path(path).read_text())["questions"]


def system_prompt(now, town=None, canton=None):
    """Same text for every arm. The town appears only in the location variant."""
    parts = [ANSWER_RULE, now.strftime("Today is %A %-d %B %Y, %H:%M local time.")]
    if town:
        where = f"{town}, canton {canton}" if canton else town
        parts.append(f"The household is in {where}, Switzerland.")
    return " ".join(parts)


# ---------------------------------------------------------------- Claude

def claude_request(arm, question, system, town=None, canton=None):
    tool = {"type": "web_search_20250305", "name": "web_search", "max_uses": 2}
    if town:
        loc = {"type": "approximate", "city": town, "country": "CH", "timezone": "Europe/Zurich"}
        if canton:
            loc["region"] = canton
        tool["user_location"] = loc
    return {
        "model": arm["model"], "max_tokens": MAX_OUTPUT_TOKENS, "system": system,
        "messages": [{"role": "user", "content": question}],
        "tools": [tool], "output_config": {"effort": arm["effort"]},
    }


def parse_claude(resp):
    """Answer = the text after the last search result; text before it is preamble
    ("I'll search for..."), which production must not speak."""
    preamble, answer, searches = [], [], 0
    for block in resp.content:
        kind = getattr(block, "type", None)
        if kind == "text":
            answer.append(block.text)
        elif kind == "web_search_tool_result":
            preamble.extend(answer)
            answer = []
    usage = resp.usage
    server = getattr(usage, "server_tool_use", None)
    if server is not None:
        searches = getattr(server, "web_search_requests", 0) or 0
    return {
        "answer": "".join(answer).strip(), "preamble": "".join(preamble).strip(),
        "searches": searches, "stop_reason": resp.stop_reason,
        "input_tokens": usage.input_tokens, "output_tokens": usage.output_tokens,
    }


class ClaudeClient:
    def __init__(self, key=None):
        self._sdk = self._client = None
        if key:
            import anthropic  # lazy: only live runs need the SDK
            self._sdk = anthropic
            # The key is passed in, so the SDK does not fall back to the environment.
            # No retries: a silent retry would hide a slow or failed call from the timing.
            self._client = anthropic.Anthropic(api_key=key, timeout=CALL_TIMEOUT_S, max_retries=0)

    def call(self, arm, question, system, town=None, canton=None):
        if self._client is None:
            return {"error": "no_key"}
        sdk = self._sdk
        try:
            resp = self._client.messages.create(**claude_request(arm, question, system, town, canton))
        except sdk.APITimeoutError:
            return {"error": "timeout"}
        except sdk.RateLimitError as e:
            return {"error": "quota", "status": 429, "detail": str(e)[:300]}
        except sdk.APIStatusError as e:
            return {"error": "http", "status": e.status_code, "detail": str(e)[:300]}
        except sdk.APIConnectionError as e:
            return {"error": "network", "detail": str(e)[:300]}
        out = parse_claude(resp)
        out["status"] = 200
        out["raw"] = resp.model_dump(mode="json")
        return out


# ---------------------------------------------------------------- Gemini

GEMINI_HOST = "generativelanguage.googleapis.com"
GEMINI_PATH = "/v1beta/interactions"
GEMINI_API_REVISION = "2026-05-20"  # design D1


def gemini_request(arm, question, system):
    return {
        "model": arm["model"], "system_instruction": system, "input": question,
        "tools": [{"type": "google_search"}],
        "generation_config": {"max_output_tokens": MAX_OUTPUT_TOKENS,
                              "thinking_level": arm["effort"]},
    }


def parse_gemini(body):
    """Shape from design D1 (read from Google's docs, not yet seen live): the answer is
    the last `model_output` step; `google_search_call` steps count the searches."""
    steps = body.get("steps") or []
    searches = sum(1 for s in steps if s.get("type") == "google_search_call")
    outputs = [s for s in steps if s.get("type") == "model_output"]
    answer = ""
    if outputs:
        answer = "".join(c.get("text", "") for c in outputs[-1].get("content") or []).strip()
    usage = body.get("usage") or {}
    return {
        "answer": answer, "preamble": "", "searches": searches,
        "stop_reason": body.get("status"),
        "input_tokens": usage.get("total_input_tokens"),
        "output_tokens": usage.get("total_output_tokens"),
    }


class GeminiClient:
    """One keep-alive connection, like the orchestrator's client will hold."""

    def __init__(self, key=None):
        self._key = key or ""
        self._conn = None

    def _post(self, payload):
        if self._conn is None:
            self._conn = http.client.HTTPSConnection(GEMINI_HOST, timeout=CALL_TIMEOUT_S)
        self._conn.request("POST", GEMINI_PATH, body=payload, headers={
            "x-goog-api-key": self._key, "Api-Revision": GEMINI_API_REVISION,
            "content-type": "application/json"})
        resp = self._conn.getresponse()
        return resp.status, resp.read()

    def call(self, arm, question, system, town=None, canton=None):
        if not self._key:
            return {"error": "no_key"}
        payload = json.dumps(gemini_request(arm, question, system))
        reconnected = False
        try:
            try:
                status, data = self._post(payload)
            except (http.client.RemoteDisconnected, BrokenPipeError, ConnectionResetError):
                self._conn, reconnected = None, True  # the server closed an idle connection
                status, data = self._post(payload)
        except TimeoutError:
            self._conn = None
            return {"error": "timeout"}
        except (OSError, http.client.HTTPException) as e:
            self._conn = None
            return {"error": "network", "detail": str(e)[:300]}
        if status == 429:
            return {"error": "quota", "status": status, "detail": data[:300].decode("utf-8", "replace")}
        if status // 100 != 2:
            return {"error": "http", "status": status, "detail": data[:300].decode("utf-8", "replace")}
        try:
            body = json.loads(data)
        except ValueError:
            return {"error": "malformed", "status": status}
        out = parse_gemini(body)
        out.update(status=status, raw=body, reconnected=reconnected)
        return out


# ---------------------------------------------------------------- run

def call_key(row):
    return (row["arm"], row["qid"], row["variant"], row["pass"])


# Errors a re-run replaces: they come from the eval's setup (rate limit, missing key, a
# wrong request shape, the network dropping), not from the model being slow or wrong.
# A timeout, an empty or a malformed answer is a result and is kept.
RETRYABLE = {"quota", "no_key", "http", "network"}


def read_calls(out_dir):
    """The last row per call wins, so a re-run replaces a retryable error."""
    path = Path(out_dir) / "calls.jsonl"
    if not path.exists():
        return []
    latest = {}
    for line in path.read_text().splitlines():
        if line.strip():
            row = json.loads(line)
            latest[call_key(row)] = row
    return list(latest.values())


def plan(questions, arm_names, pass_no, town_known=False):
    """Every question for every arm. The arm order rotates per question so no arm always
    goes first. Group A runs with and without the town on pass 1 (the location test). On
    the timing passes it runs with the town when one is configured: pass 1 on 2026-11-15
    showed the Claude arms mostly do not search a local question without it, so timing
    the no-town form would time the wrong thing."""
    items = []
    for i, q in enumerate(questions):
        if q["group"] != "A":
            variants = ["none"]
        elif pass_no == 1:
            variants = ["none", "town"]
        else:
            variants = ["town"] if town_known else ["none"]
        order = arm_names[i % len(arm_names):] + arm_names[:i % len(arm_names)]
        for variant in variants:
            items.extend((arm, q, variant) for arm in order)
    return items


def run_pass(out_dir, questions, arm_names, pass_no, clients, town=None, canton=None,
             now=datetime.datetime.now, clock=time.perf_counter, gap_s=0.5, log=print):
    out_dir = Path(out_dir)
    (out_dir / "raw").mkdir(parents=True, exist_ok=True)
    done = {call_key(r) for r in read_calls(out_dir) if r.get("error") not in RETRYABLE}
    warm = set()
    made = 0
    with open(out_dir / "calls.jsonl", "a") as f:
        for arm_name, q, variant in plan(questions, arm_names, pass_no, bool(town)):
            key = (arm_name, q["id"], variant, pass_no)
            if key in done:
                continue
            if variant == "town" and not town:
                raise SystemExit("the location variant needs radiobox_home_town in the SOPS file")
            loc = (town, canton) if variant == "town" else (None, None)
            started = now()
            t0 = clock()
            res = clients[ARMS[arm_name]["provider"]].call(
                ARMS[arm_name], q["text"], system_prompt(started, *loc), *loc)
            total_s = round(clock() - t0, 3)
            if not res.get("error") and not res.get("answer"):
                res["error"] = "empty"
            raw = res.pop("raw", None)
            row = {"arm": arm_name, "model": ARMS[arm_name]["model"],
                   "effort": ARMS[arm_name]["effort"], "qid": q["id"], "group": q["group"],
                   "variant": variant, "pass": pass_no, "started": started.isoformat(timespec="seconds"),
                   "total_s": total_s, "cold": arm_name not in warm, **res}
            warm.add(arm_name)
            f.write(json.dumps(row, ensure_ascii=False) + "\n")
            f.flush()
            if raw is not None:
                name = f"{arm_name}_{q['id']}_{variant}_p{pass_no}.json"
                (out_dir / "raw" / name).write_text(json.dumps(raw, ensure_ascii=False))
            made += 1
            log(f"{arm_name:15} {q['id']:4} {variant:5} {total_s:6.2f}s "
                f"searches={res.get('searches', '-')} {res.get('error') or (res.get('answer') or '')[:70]}")
            if gap_s:
                time.sleep(gap_s)
    return made


# ---------------------------------------------------------------- grading

def speech_problems(answer):
    """Automatic fit-for-speech checks (design: at most two sentences and 40 words,
    no URL, markdown or list)."""
    problems = []
    # A sentence ends where the next word starts with a capital, so "8 p.m. today" is one.
    sentences = [s for s in re.split(r"(?<=[.!?])\s+(?=[A-Z\"'])", answer.strip()) if s]
    if len(sentences) > 2:
        problems.append("sentences")
    if len(answer.split()) > 40:
        problems.append("words")
    if re.search(r"https?://|www\.|\b[\w-]+\.(com|ch|org|net|co\.uk)\b", answer, re.I):
        problems.append("url")
    if re.search(r"[*#`]|\[[^\]]+\]\([^)]+\)|^\s*(-|\d+\.)\s", answer, re.M):
        problems.append("markdown")
    return problems


def auto_grade(question, answer):
    """Group C only: 'c' when the fixed truth is plainly in the answer, else None, which
    sends the answer to the blind sheet. It never marks an answer wrong by itself."""
    pattern = question.get("accept")
    if pattern and re.search(pattern, answer, re.I):
        return "c"
    return None


def read_truth(out_dir, questions):
    truth = {q["id"]: q.get("truth", "") for q in questions}
    path = Path(out_dir) / "truth.csv"
    if path.exists():
        with open(path, newline="") as f:
            for row in csv.DictReader(f):
                if row.get("truth", "").strip():
                    truth[row["id"]] = row["truth"].strip()
    return truth


def write_truth_template(out_dir, questions):
    path = Path(out_dir) / "truth.csv"
    if path.exists():
        raise SystemExit(f"{path} exists; not overwriting")
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, "w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["id", "question", "truth"])
        for q in questions:
            if q["group"] != "C":
                w.writerow([q["id"], q["text"], q.get("truth", "")])
    return path


def _norm(answer):
    return re.sub(r"\s+", " ", answer.strip().lower())


ASKS_FOR_LOCATION = re.compile(
    r"which (town|gemeinde|municipality|city|canton|migros|coop|pharmacy|pool|cinema|school|one)"
    r"|where you|your (town|location|area|gemeinde|municipality|canton)"
    r"|don't know (where|which)|what (town|city|area)|tell me (the|your|which)", re.I)
# Sheet order: the rows that decide the result first, the no-town local rows last.
SHEET_SECTIONS = {("A", "town"): 0, ("B", "none"): 1, ("D", "none"): 2, ("E", "none"): 3,
                  ("C", "none"): 4, ("A", "none"): 5}


def build_sheet(calls, questions, truth, seed=0):
    """Blind rows for pass 1: no arm, model or provider. Identical answers to the same
    question share one row. Rows for one question sit together, in random order, so one
    truth is read once. A local question asked without the town whose answer only asks
    where the household is comes pre-marked `d`; the grader can change it.
    Returns (rows, key) where key maps row id -> call keys."""
    by_id = {q["id"]: q for q in questions}
    groups = {}
    for c in calls:
        if c["pass"] != 1 or c.get("error"):
            continue
        q = by_id[c["qid"]]
        if auto_grade(q, c["answer"]):
            continue
        groups.setdefault((c["qid"], c["variant"], _norm(c["answer"])), []).append(c)
    rng = random.Random(seed)
    items = [(k, members, rng.random()) for k, members in sorted(groups.items())]
    items.sort(key=lambda t: (SHEET_SECTIONS.get((by_id[t[0][0]]["group"], t[0][1]), 9),
                              int(t[0][0][1:]), t[2]))
    rows, key = [], {}
    for n, ((qid, variant, _), members, _r) in enumerate(items, 1):
        row_id = f"r{n:03d}"
        answer = members[0]["answer"]
        only_asks = by_id[qid]["group"] == "A" and variant == "none" and ASKS_FOR_LOCATION.search(answer)
        rows.append({"row": row_id, "id": qid, "location_given": "yes" if variant == "town" else "no",
                     "question": by_id[qid]["text"], "truth": truth.get(qid, ""),
                     "answer": answer, "grade": "d" if only_asks else ""})
        key[row_id] = [list(call_key(m)) for m in members]
    return rows, key


def write_sheet(out_dir, rows, key, force=False):
    out_dir = Path(out_dir)
    if (out_dir / "grading.csv").exists() and not force:
        raise SystemExit(f"{out_dir / 'grading.csv'} exists; --force replaces it and any grades in it")
    with open(out_dir / "grading.csv", "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
        w.writeheader()
        w.writerows(rows)
    (out_dir / "grading-key.json").write_text(json.dumps(key))


def read_grades(out_dir):
    """call key -> grade letter, from the filled-in sheet and its key."""
    out_dir = Path(out_dir)
    if not (out_dir / "grading.csv").exists():
        return {}
    key = json.loads((out_dir / "grading-key.json").read_text())
    grades = {}
    with open(out_dir / "grading.csv", newline="") as f:
        for row in csv.DictReader(f):
            g = row.get("grade", "").strip().lower()[:1]
            if g in GRADES:
                for k in key[row["row"]]:
                    grades[tuple(k)] = g
    return grades


# ---------------------------------------------------------------- report

def percentile(values, p):
    """Nearest-rank percentile; None for an empty list."""
    if not values:
        return None
    s = sorted(values)
    return s[max(0, min(len(s) - 1, -(-len(s) * p // 100) - 1))]


def _fmt(x):
    return "-" if x is None else f"{x:.2f}"


def speed_stats(calls):
    """Warm calls only; a call that errored counts as over budget."""
    warm = [c for c in calls if not c.get("cold")]
    ok = [c for c in warm if not c.get("error")]
    searched = [c["total_s"] for c in ok if c.get("searches")]
    direct = [c["total_s"] for c in ok if not c.get("searches")]
    over = sum(1 for c in warm if c.get("error") or c["total_s"] > BUDGET_S)
    share = over / len(warm) if warm else 0.0
    p95 = percentile(searched, 95)
    return {
        "n": len(warm), "errors": len(warm) - len(ok),
        "searched_p50": percentile(searched, 50), "searched_p95": p95,
        "searched_max": max(searched) if searched else None,
        "direct_p50": percentile(direct, 50), "direct_p95": percentile(direct, 95),
        "over_share": share,
        "passes_speed": bool(searched) and p95 <= P95_LIMIT_S and share <= OVER_BUDGET_SHARE,
        "cold": [c["total_s"] for c in calls if c.get("cold") and not c.get("error")],
    }


def scored_calls(calls):
    """Pass 1 calls that count for answers and search behaviour. Local questions (group A)
    are scored as asked with the town when that variant was run, because without it most
    arms can only ask where the household is; every other group has one variant."""
    p1 = [c for c in calls if c["pass"] == 1]
    a_variant = "town" if any(c["group"] == "A" and c["variant"] == "town" for c in p1) else "none"
    return [c for c in p1 if c["variant"] == (a_variant if c["group"] == "A" else "none")]


def grade_counts(calls, questions, grades):
    """Per group, counts by grade plus 'ungraded' and 'error', over scored_calls()."""
    by_id = {q["id"]: q for q in questions}
    counts = {}
    for c in scored_calls(calls):
        if c.get("error"):
            g = "error"
        else:
            g = auto_grade(by_id[c["qid"]], c["answer"]) or grades.get(call_key(c))
            g = GRADES.get(g, "ungraded")
        counts.setdefault(c["group"], {}).setdefault(g, 0)
        counts[c["group"]][g] += 1
    return counts


def _sum(counts, groups, grade):
    return sum(counts.get(g, {}).get(grade, 0) for g in groups)


def claude_cost(calls):
    usd = 0.0
    for c in calls:
        price = CLAUDE_PRICES.get(c.get("model"))
        if price and not c.get("error"):
            usd += (c.get("input_tokens") or 0) * price[0] / 1e6
            usd += (c.get("output_tokens") or 0) * price[1] / 1e6
            usd += (c.get("searches") or 0) * CLAUDE_SEARCH_USD
    return usd


def build_report(calls, questions, grades):
    arms = [a for a in ARMS if any(c["arm"] == a for c in calls)]
    per = {a: [c for c in calls if c["arm"] == a] for a in arms}
    speed = {a: speed_stats(per[a]) for a in arms}
    eff = {a: grade_counts(per[a], questions, grades) for a in arms}
    out = ["# Web-query provider eval: results", "",
           f"{len(calls)} calls; passes {sorted({c['pass'] for c in calls})}.", "",
           "## Speed (warm calls, every pass and variant, seconds)", "",
           "| Arm | Calls | Errors | Searched p50 | Searched p95 | Searched max | Direct p50 | Direct p95 | Over 6 s | Speed rule |",
           "|---|---|---|---|---|---|---|---|---|---|"]
    for a in arms:
        s = speed[a]
        out.append(f"| {a} | {s['n']} | {s['errors']} | {_fmt(s['searched_p50'])} | {_fmt(s['searched_p95'])} | "
                   f"{_fmt(s['searched_max'])} | {_fmt(s['direct_p50'])} | {_fmt(s['direct_p95'])} | "
                   f"{s['over_share']:.0%} | {'pass' if s['passes_speed'] else 'FAIL'} |")
    out += ["", "Cold first calls: " + "; ".join(
        f"{a} {', '.join(_fmt(x) for x in speed[a]['cold']) or '-'}" for a in arms), "",
        "## Answers (pass 1; local questions as asked with the town)", "",
        "| Arm | A+B wrong | A+B correct | A+B declined | C correct | D wrong | D correct | E wrong | Errors | Ungraded |",
        "|---|---|---|---|---|---|---|---|---|---|"]
    for a in arms:
        e = eff[a]
        out.append(f"| {a} | {_sum(e, 'AB', 'wrong')} | {_sum(e, 'AB', 'correct')} | {_sum(e, 'AB', 'declined')} | "
                   f"{_sum(e, 'C', 'correct')} | {_sum(e, 'D', 'wrong')} | {_sum(e, 'D', 'correct')} | "
                   f"{_sum(e, 'E', 'wrong')} | {_sum(e, 'ABCDE', 'error')} | {_sum(e, 'ABCDE', 'ungraded')} |")
    out += ["", "## Search behaviour and fit for speech (pass 1; local questions with the town)", "",
            "| Arm | Missed searches (A, B) | Needless searches (C, E) | Unfit for speech | Spoke a preamble |",
            "|---|---|---|---|---|"]
    for a in arms:
        p1 = [c for c in scored_calls(per[a]) if not c.get("error")]
        missed = sum(1 for c in p1 if c["group"] in "AB" and not c.get("searches"))
        needless = sum(1 for c in p1 if c["group"] in "CE" and c.get("searches"))
        unfit = sum(1 for c in p1 if speech_problems(c["answer"]))
        preamble = sum(1 for c in p1 if c.get("preamble"))
        out.append(f"| {a} | {missed} | {needless} | {unfit} | {preamble} |")
    out += ["", "## Location (group A, pass 1): correct answers", "",
            "| Arm | Without the town | With the town |", "|---|---|---|"]
    for a in arms:
        def correct(variant):
            rows = [c for c in per[a] if c["pass"] == 1 and c["group"] == "A"
                    and c["variant"] == variant and not c.get("error")]
            return sum(1 for c in rows if grades.get(call_key(c)) == "c"), len(rows)
        (n0, t0), (n1, t1) = correct("none"), correct("town")
        out.append(f"| {a} | {n0} of {t0} | {n1} of {t1} |")
    out += ["", "## Pairs: bigger at low effort vs smaller at medium", "",
            "| Pair | A+B wrong | A+B correct | Searched p50 | Searched p95 |", "|---|---|---|---|---|"]
    for big, small in PAIRS:
        if big in per and small in per:
            out.append(f"| {big} vs {small} | {_sum(eff[big], 'AB', 'wrong')} vs {_sum(eff[small], 'AB', 'wrong')} | "
                       f"{_sum(eff[big], 'AB', 'correct')} vs {_sum(eff[small], 'AB', 'correct')} | "
                       f"{_fmt(speed[big]['searched_p50'])} vs {_fmt(speed[small]['searched_p50'])} | "
                       f"{_fmt(speed[big]['searched_p95'])} vs {_fmt(speed[small]['searched_p95'])} |")
    out += ["", f"Claude cost for these calls: ${claude_cost(calls):.2f} "
                "(tokens and searches at list price; Gemini cost is not computed)."]
    return "\n".join(out) + "\n"


# ---------------------------------------------------------------- CLI

def _clients(arm_names, secrets):
    providers = {ARMS[a]["provider"] for a in arm_names}
    clients = {}
    if "claude" in providers:
        clients["claude"] = ClaudeClient(secrets["anthropic"])
    if "gemini" in providers:
        clients["gemini"] = GeminiClient(secrets["gemini"])
    return clients


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("command", choices=["probe", "truth", "run", "sheet", "report"])
    p.add_argument("--out", default=str(DEFAULT_OUT))
    p.add_argument("--arms", default=",".join(ARMS), help="comma-separated arm names")
    p.add_argument("--pass", dest="pass_no", type=int, default=1)
    p.add_argument("--ids", default="", help="comma-separated question ids (default: all)")
    p.add_argument("--secrets", default=str(SECRETS_FILE), help="SOPS file holding the keys and the town")
    p.add_argument("--force", action="store_true", help="sheet: replace an existing grading.csv")
    args = p.parse_args(argv)
    out_dir = Path(args.out)
    arm_names = [a for a in args.arms.split(",") if a]
    unknown = [a for a in arm_names if a not in ARMS]
    if unknown:
        p.error(f"unknown arms: {unknown}")
    questions = load_questions()
    if args.ids:
        wanted = set(args.ids.split(","))
        questions = [q for q in questions if q["id"] in wanted]
    secrets = load_secrets(args.secrets) if args.command in ("probe", "run") else {}
    town, canton = secrets.get("town"), secrets.get("canton")

    if args.command == "truth":
        print(f"wrote {write_truth_template(out_dir, questions)}: fill in the truth column before the run")
    elif args.command == "probe":
        probe = [q for q in load_questions() if q["id"] in ("B2", "C2")]
        run_pass(out_dir / "probe", probe, arm_names, 0, _clients(arm_names, secrets), gap_s=0)
        print(f"raw responses: {out_dir / 'probe' / 'raw'}")
    elif args.command == "run":
        made = run_pass(out_dir, questions, arm_names, args.pass_no, _clients(arm_names, secrets), town, canton)
        print(f"{made} calls made; log: {out_dir / 'calls.jsonl'}")
    elif args.command == "sheet":
        rows, key = build_sheet(read_calls(out_dir), load_questions(), read_truth(out_dir, load_questions()))
        if not rows:
            raise SystemExit("nothing to grade: no pass 1 answers")
        write_sheet(out_dir, rows, key, force=args.force)
        print(f"{len(rows)} rows: {out_dir / 'grading.csv'} (grade column: "
              + ", ".join(f"{k}={v}" for k, v in GRADES.items()) + ")")
    elif args.command == "report":
        text = build_report(read_calls(out_dir), load_questions(), read_grades(out_dir))
        (out_dir / "report.md").write_text(text)
        print(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
