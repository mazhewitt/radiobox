#!/usr/bin/env python3
"""Kev vs Gemma on Radiobox's classification-shaped calls. Stdlib only.

    python3 run_spike.py --arm all --out results/kev-4b

Needs a Kev server (default http://127.0.0.1:8009) and local Ollama with the
production intent model. The Gemma legs are Python replicas of the production
request bodies and parsers (follow_up.rs, ranker.rs, picker.rs, ollama.rs) —
replicas, not the Rust code itself.
"""
import argparse
import csv
import glob
import json
import os
import random
import re
import statistics
import time
import urllib.request

import cases

REPO = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "..", ".."))


def post(url, body, timeout=120):
    req = urllib.request.Request(url, data=json.dumps(body).encode(), headers={"content-type": "application/json"})
    t0 = time.perf_counter()
    with urllib.request.urlopen(req, timeout=timeout) as r:
        out = json.loads(r.read())
    return out, (time.perf_counter() - t0) * 1000


# ── Kev ───────────────────────────────────────────────────────────────────────

def kev(args, state, questions):
    out, wall = post(f"{args.kev}/v1/systemone", {"state": state, "model": "kev-latest", "questions": questions})
    return out["answers"], wall, out.get("latency_ms")


# ── Gemma replicas ────────────────────────────────────────────────────────────

def gemma_pick_skill(args, system, user):
    """ollama.rs `pick_skill`."""
    out, wall = post(f"{args.ollama}/api/chat", {
        "model": args.gemma,
        "messages": [{"role": "system", "content": system}, {"role": "user", "content": user}],
        "stream": False, "think": False,
        "options": {"num_predict": 16, "temperature": 0.0},
        "keep_alive": "24h",
    })
    return out["message"]["content"].strip(), wall


RANK_SYSTEM = (
    "You are a BBC audio assistant. Given a user query and a numbered list of BBC programme titles, "
    "pick the title that genuinely matches what the user asked for. The list may contain NO good "
    "match — in that case you MUST return null. Do not pick the closest or least-bad option when "
    "none of the titles actually matches the request; a wrong programme is worse than none. "
    "Return ONLY a JSON object with two fields: "
    "`index` (the 0-based integer of the genuinely-matching title, or null if none genuinely match) and "
    "`reason` (one short sentence). Do not add any other text."
)


def gemma_rank(args, query, titles):
    """ranker.rs `rank_candidates_once` → title | "none" | "invalid"."""
    numbered = "\n".join(f"{i}: {t}" for i, t in enumerate(titles))
    out, wall = post(f"{args.ollama}/api/chat", {
        "model": args.gemma,
        "messages": [{"role": "system", "content": RANK_SYSTEM},
                     {"role": "user", "content": f"Query: {query}\nCandidates:\n{numbered}"}],
        "think": False, "stream": False, "format": "json", "keep_alive": "24h",
        "options": {"temperature": 0.0},
    })
    content = out["message"]["content"]
    a, b = content.find("{"), content.rfind("}")
    span = content[a:b + 1] if a != -1 and b >= a else content.strip()
    try:
        idx = json.loads(span).get("index")
    except (ValueError, AttributeError):
        return "invalid", wall
    if idx is None:
        return "none", wall
    if isinstance(idx, int) and 0 <= idx < len(titles):
        return titles[idx], wall
    return "invalid", wall


def decider_prompt(case):
    """follow_up.rs `build_decider_prompt`."""
    s = ("You are deciding how to handle a short reply the user gave to a question. "
         "Do NOT answer the reply, do NOT call any tool, do NOT extract details. "
         "Reply with EXACTLY ONE of the following tokens and nothing else:\n")
    if case["kind"] == "open":
        s += "- command — the reply is a complete, self-contained command\n"
        s += "- unrelated — the reply is none of the above\n"
    else:
        s += "- answer:<id> — the reply chooses one of these options (use its exact id):\n"
        for cid, label in case["cands"]:
            s += f"    {cid} — {label}\n"
        s += "- command — the reply is a different complete, self-contained command\n"
        s += "- unrelated — the reply is none of the above\n"
    return s + "\nThe question asked was: " + case["prompt"][:200]


def parse_decision(raw):
    """follow_up.rs `parse_decision` → "answer:<id>" | "command" | "unrelated" | "invalid"."""
    cleaned = raw.strip()
    for pre in ("```json", "```"):
        if cleaned.startswith(pre):
            cleaned = cleaned[len(pre):]
    if cleaned.endswith("```"):
        cleaned = cleaned[:-3]
    lower = cleaned.strip().lower()
    if lower.startswith("answer"):
        after = lower[len("answer"):]
        if after == "" or after[0] == ":" or after[0].isspace():
            m = re.match(r"[a-z0-9_\-]+", after.lstrip(": \t\n"))
            return f"answer:{m.group(0)}" if m else "invalid"
    first = lower.split()[0] if lower.split() else ""
    return first if first in ("command", "unrelated") else "invalid"


def picker_system():
    """picker.rs `Picker::from_refs`."""
    s = ("Decide which handler should take the user's utterance. Reply with one of these "
         "ids and nothing else — no punctuation, no explanation, no quotes.\n\n")
    for sid, desc in cases.PICKER_SKILLS + [cases.PICKER_FALLTHROUGH]:
        s += f"- {sid} — {desc}\n"
    return s


def clean_picker_response(raw):
    first = raw.strip().split()[0] if raw.strip().split() else ""
    return re.sub(r"^[^A-Za-z0-9_]+|[^A-Za-z0-9_]+$", "", first).lower()


# ── Shape variants ────────────────────────────────────────────────────────────

def variants(text):
    """The transcript shapes an ASR model bump produces: casing and punctuation only."""
    bare = text.rstrip(".?!")
    out = [text, text.lower(), bare, bare.lower()]
    words = bare.lower().split()
    if len(words) >= 2:
        out.append(f"{words[0]}, {' '.join(words[1:])}")
    seen, uniq = set(), []
    for v in out:
        if v not in seen:
            seen.add(v)
            uniq.append(v)
    return uniq


def pct(n, d):
    return f"{n}/{d} ({100 * n / d:.0f}%)" if d else "0/0"


def med(xs):
    return round(statistics.median(xs), 1) if xs else None


def p90(xs):
    return round(sorted(xs)[int(0.9 * (len(xs) - 1))], 1) if xs else None


# ── Arm: follow-up decider ────────────────────────────────────────────────────

def kev_decide(args, case, reply):
    state = f'The assistant asked: "{case["prompt"]}"\nThe user replied: "{reply}"'
    criteria = {}
    for _cid, label in case["cands"]:
        criteria[label] = "the reply chooses this option"
    criteria["command"] = ("the reply is a complete, self-contained command" if case["kind"] == "open"
                           else "the reply is a different complete, self-contained command")
    criteria["unrelated"] = "the reply is none of the above"
    ans, wall, model_ms = kev(args, state, {"d": {
        "type": "choice", "instructions": "How should the user's reply be handled?", "criteria": criteria}})
    a = ans["d"]
    by_label = {label: cid for cid, label in case["cands"]}
    pick = f"answer:{by_label[a['choice']]}" if a["choice"] in by_label else a["choice"]
    return pick, max(a["probabilities"].values()), wall, model_ms


def arm_decider(args):
    rows = []
    for rep in range(args.passes):
        for ci, case in enumerate(cases.DECIDER):
            for vi, reply in enumerate(variants(case["reply"])):
                k_pick, k_p, k_wall, k_ms = kev_decide(args, case, reply)
                raw, g_wall = gemma_pick_skill(args, decider_prompt(case), reply)
                rows.append({"pass": rep, "case": ci, "variant": vi, "kind": case["kind"], "reply": reply,
                             "expect": case["expect"], "src": case["src"],
                             "kev": k_pick, "kev_p": round(k_p, 3), "kev_wall_ms": round(k_wall, 1), "kev_model_ms": k_ms,
                             "gemma": parse_decision(raw), "gemma_raw": raw, "gemma_wall_ms": round(g_wall, 1)})
    summary = {"n_cases": len(cases.DECIDER), "n_calls_per_model": len(rows)}
    for m in ("kev", "gemma"):
        ok = [r for r in rows if r[m] == r["expect"]]
        base = [r for r in rows if r["variant"] == 0 and r["pass"] == 0]
        summary[m] = {
            "accuracy_all_shapes": pct(len(ok), len(rows)),
            "accuracy_canonical_shape": pct(sum(r[m] == r["expect"] for r in base), len(base)),
            "invalid": sum(r[m] == "invalid" for r in rows),
            "wall_ms_p50": med([r[f"{m}_wall_ms"] for r in rows]),
            "wall_ms_p90": p90([r[f"{m}_wall_ms"] for r in rows]),
        }
        # a case "flips" if its decision is not the same across every shape (within a pass)
        flips = 0
        for ci in range(len(cases.DECIDER)):
            picks = {r[m] for r in rows if r["case"] == ci and r["pass"] == 0}
            flips += len(picks) > 1
        summary[m]["cases_flipping_across_shapes"] = pct(flips, len(cases.DECIDER))
        # run-to-run: same (case, variant) giving a different answer in a later pass
        first = {(r["case"], r["variant"]): r[m] for r in rows if r["pass"] == 0}
        unstable = {(r["case"], r["variant"]) for r in rows if r["pass"] > 0 and first[(r["case"], r["variant"])] != r[m]}
        summary[m]["calls_differing_between_passes"] = pct(len(unstable), len(first))
    right = [r["kev_p"] for r in rows if r["kev"] == r["expect"]]
    wrong = [r["kev_p"] for r in rows if r["kev"] != r["expect"]]
    summary["kev"]["p_top_when_right_p50"] = med(right)
    summary["kev"]["p_top_when_wrong_p50"] = med(wrong)
    summary["kev"]["model_ms_p50"] = med([r["kev_model_ms"] for r in rows if r["kev_model_ms"] is not None])
    return rows, summary


# ── Arm: ranker ───────────────────────────────────────────────────────────────

NONE_DESC = "None of the listed titles genuinely matches what the user asked for"


def kev_rank_choice(args, q, titles):
    criteria = {t: None for t in titles}
    criteria["none"] = NONE_DESC
    ans, wall, model_ms = kev(args, f'The user asked to play: "{q}"', {"r": {
        "type": "choice",
        "instructions": "Which BBC programme title genuinely matches what the user asked for? "
                        "A wrong programme is worse than none.",
        "criteria": criteria}})
    a = ans["r"]
    return a["choice"], a["probabilities"], wall, model_ms


def kev_rank_noul(args, q, titles):
    """One independent yes/no per title: no option-order effect by construction."""
    questions = {f"t{i}": {"type": "noul",
                           "instructions": f'Is the BBC programme "{t}" genuinely the programme the user asked for?'}
                 for i, t in enumerate(titles)}
    ans, wall, model_ms = kev(args, f'The user asked to play: "{q}"', questions)
    probs = {t: ans[f"t{i}"]["noul"] for i, t in enumerate(titles)}
    best = max(probs, key=probs.get)
    return (best if probs[best] >= 0.5 else "none"), probs, wall, model_ms


def orders(titles, n, seed):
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


def arm_ranker(args):
    rows = []
    for ci, case in enumerate(cases.RANKER):
        for oi, order in enumerate(orders(case["cands"], args.orders, ci)):
            kc, kc_probs, kc_wall, kc_ms = kev_rank_choice(args, case["q"], order)
            kn, kn_probs, kn_wall, kn_ms = kev_rank_noul(args, case["q"], order)
            g, g_wall = gemma_rank(args, case["q"], order)
            rows.append({"case": ci, "order": oi, "q": case["q"], "cands": order, "accept": case["accept"], "src": case["src"],
                         "kev_choice": kc, "kev_choice_p": round(max(kc_probs.values()), 3),
                         "kev_choice_wall_ms": round(kc_wall, 1), "kev_choice_model_ms": kc_ms,
                         "kev_noul": kn, "kev_noul_p": round(max(kn_probs.values()), 3),
                         "kev_noul_wall_ms": round(kn_wall, 1), "kev_noul_model_ms": kn_ms,
                         "gemma": g, "gemma_wall_ms": round(g_wall, 1)})
    summary = {"n_cases": len(cases.RANKER), "n_orders": args.orders}
    for m in ("kev_choice", "kev_noul", "gemma"):
        first = [r for r in rows if r["order"] == 0]
        refuse = [r for r in rows if r["accept"] == ["none"]]
        summary[m] = {
            "accuracy_original_order": pct(sum(r[m] in r["accept"] for r in first), len(first)),
            "accuracy_all_orders": pct(sum(r[m] in r["accept"] for r in rows), len(rows)),
            "must_refuse_correct": pct(sum(r[m] == "none" for r in refuse), len(refuse)),
            "wrong_programme_played": pct(sum(r[m] not in r["accept"] and r[m] not in ("none", "invalid") for r in rows), len(rows)),
            "invalid": sum(r[m] == "invalid" for r in rows),
            "cases_changing_with_order": pct(sum(len({r[m] for r in rows if r["case"] == ci}) > 1
                                                 for ci in range(len(cases.RANKER))), len(cases.RANKER)),
            "wall_ms_p50": med([r[f"{m}_wall_ms"] for r in rows]),
            "wall_ms_p90": p90([r[f"{m}_wall_ms"] for r in rows]),
        }
    return rows, summary


# ── Arm: picker (LLM leg) ─────────────────────────────────────────────────────

def picker_cases():
    out = []
    with open(os.path.join(REPO, "sounds", "picker_aug.csv"), newline="") as f:
        for row in csv.DictReader(f):
            out.append({"utt": row["transcript"], "expect": cases.picker_class_for_tool(row["tool"]),
                        "tool": row["tool"], "src": "picker_aug"})
    pattern = os.path.join(REPO, "crates", "radiobox-orchestrator", "data", "activations-corpus", "*.json")
    for path in sorted(glob.glob(pattern)):
        with open(path) as f:
            d = json.load(f)
        asr, intent = d.get("asr") or {}, d.get("intent") or {}
        if asr.get("transcript") and intent.get("command"):
            out.append({"utt": asr["transcript"], "expect": cases.picker_class_for_tool(intent["command"]),
                        "tool": intent["command"], "src": "activation"})
    return out


def arm_picker(args):
    system = picker_system()
    criteria = {sid: desc for sid, desc in cases.PICKER_SKILLS + [cases.PICKER_FALLTHROUGH]}
    valid = set(criteria)
    rows = []
    for case in picker_cases():
        ans, k_wall, k_ms = kev(args, f'The user said: "{case["utt"]}"', {"p": {
            "type": "choice", "instructions": "Decide which handler should take the user's utterance.",
            "criteria": criteria}})
        a = ans["p"]
        raw, g_wall = gemma_pick_skill(args, system, case["utt"])
        g = clean_picker_response(raw)
        rows.append({**case, "kev": a["choice"], "kev_p": round(max(a["probabilities"].values()), 3),
                     "kev_wall_ms": round(k_wall, 1), "kev_model_ms": k_ms,
                     "gemma": g if g in valid else "invalid", "gemma_raw": raw, "gemma_wall_ms": round(g_wall, 1)})
    summary = {"n_cases": len(rows)}
    for m in ("kev", "gemma"):
        summary[m] = {"accuracy": pct(sum(r[m] == r["expect"] for r in rows), len(rows)),
                      "invalid": sum(r[m] == "invalid" for r in rows),
                      "wall_ms_p50": med([r[f"{m}_wall_ms"] for r in rows]),
                      "wall_ms_p90": p90([r[f"{m}_wall_ms"] for r in rows])}
        for src in ("picker_aug", "activation"):
            sub = [r for r in rows if r["src"] == src]
            summary[m][f"accuracy_{src}"] = pct(sum(r[m] == r["expect"] for r in sub), len(sub))
    right = [r["kev_p"] for r in rows if r["kev"] == r["expect"]]
    wrong = [r["kev_p"] for r in rows if r["kev"] != r["expect"]]
    summary["kev"]["p_top_when_right_p50"] = med(right)
    summary["kev"]["p_top_when_wrong_p50"] = med(wrong)
    # what the prod hybrid threshold (0.7) would do with Kev's confidence
    conf = [r for r in rows if r["kev_p"] >= 0.7]
    summary["kev"]["at_p>=0.7"] = {"coverage": pct(len(conf), len(rows)),
                                   "accuracy": pct(sum(r["kev"] == r["expect"] for r in conf), len(conf))}
    return rows, summary


ARMS = {"decider": arm_decider, "ranker": arm_ranker, "picker": arm_picker}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--arm", default="all", choices=["all", *ARMS])
    ap.add_argument("--kev", default="http://127.0.0.1:8009")
    ap.add_argument("--ollama", default="http://127.0.0.1:11434")
    ap.add_argument("--gemma", default="gemma4:e4b-nvfp4")
    ap.add_argument("--passes", type=int, default=2, help="decider arm: repeat passes, to expose run-to-run changes")
    ap.add_argument("--orders", type=int, default=4, help="ranker arm: candidate orders per case")
    ap.add_argument("--out", required=True)
    args = ap.parse_args()
    os.makedirs(args.out, exist_ok=True)

    models, _ = post_get(f"{args.kev}/v1/models")
    summary = {"kev_server": models, "gemma": args.gemma}
    for name in (ARMS if args.arm == "all" else [args.arm]):
        t0 = time.time()
        rows, s = ARMS[name](args)
        s["elapsed_s"] = round(time.time() - t0, 1)
        summary[name] = s
        with open(os.path.join(args.out, f"{name}.jsonl"), "w") as f:
            for r in rows:
                f.write(json.dumps(r, ensure_ascii=False) + "\n")
        print(f"== {name}\n{json.dumps(s, indent=1, ensure_ascii=False)}", flush=True)
    with open(os.path.join(args.out, f"summary-{args.arm}.json"), "w") as f:
        json.dump(summary, f, indent=1, ensure_ascii=False)


def post_get(url):
    t0 = time.perf_counter()
    with urllib.request.urlopen(url, timeout=30) as r:
        return json.loads(r.read()), (time.perf_counter() - t0) * 1000


if __name__ == "__main__":
    main()
