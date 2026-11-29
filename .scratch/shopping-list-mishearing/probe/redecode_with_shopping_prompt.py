"""Re-examine the AUDIO of a shopping-list turn: decode it a second time with a
shopping prompt, then let Kev choose which reading is a real thing to buy.

Data: the 106 human-labelled shopping clips in the ASR eval set on the Studio
(/usr/local/var/radiobox/turn-audit/asr-eval, gold.csv + gold-dev.csv).
Recogniser: whisper large-v3 through mlx-whisper (prod runs the same weights in
whisper.cpp; expect small differences). Kev: http://127.0.0.1:8009.

Run: /usr/local/radiobox/turn-audit/.venv/bin/python redecode_with_shopping_prompt.py
Writes redecode_results.jsonl beside this file.
"""
import csv, json, re, sys, time, urllib.request
from pathlib import Path
import mlx_whisper

EVAL = Path("/usr/local/var/radiobox/turn-audit/asr-eval")
REPO = Path(__file__).resolve().parents[3]
PROD_PROMPT = (REPO / "deploy/asr-vocabulary.txt").read_text().strip()
# Usual items only. Deliberately leaves out most of the items that were misheard
# (shallots, nitrile, orchid food, ajvar, puy lentils, fennel tea, mini cokes,
# bacon, tuna), so a gain on those is not the prompt handing over the answer.
SHOP_PROMPT = ("Hey Jarvis, add oat milk to the shopping list. Hey Jarvis, put butter on the shopping list. "
               "Hey Jarvis, add eggs, cheddar, onions and olive oil to the shopping list. "
               "Hey Jarvis, add bin bags to the shopping list. Thank you.")
IN_PROMPT = {"oat milk", "butter", "eggs", "cheddar", "onions", "olive oil", "bin bags"}
MODEL = "mlx-community/whisper-large-v3-mlx"

def norm(t): return re.sub(r"\s+", " ", re.sub(r"[^\w\s&-]", "", t.lower())).strip()
def item(t):
    m = re.search(r"(?:add|put|at|and|adds|puts)\s+(.+?)\s*,?\s*(?:to|on|onto|in|from|for)?\s*(?:the |my |a )?shopping", norm(t))
    return m.group(1).strip() if m else None

def decode(wav, prompt):
    r = mlx_whisper.transcribe(str(wav), path_or_hf_repo=MODEL, language="en", initial_prompt=prompt,
                               temperature=0.0, condition_on_previous_text=False)
    return r["text"].strip()

def kev_pick(options):
    crit = {o: None for o in options}
    body = {"model": "kev-latest",
            "state": "A family adds things to a shared shopping list by voice. The speech recogniser gave these readings of the same item.",
            "questions": {"r": {"type": "choice", "instructions": "Which reading is a real thing a household would buy?", "criteria": crit}}}
    req = urllib.request.Request("http://127.0.0.1:8009/v1/systemone", json.dumps(body).encode(), {"content-type": "application/json"})
    p = json.load(urllib.request.urlopen(req, timeout=10))["answers"]["r"]["probabilities"]
    return max(p, key=p.get), p

clips = []
for f in ("gold-dev.csv", "gold.csv"):
    for r in csv.DictReader(open(EVAL / f)):
        if "shopping" in r["gold"].lower() and r["flag"] == "ok" and item(r["gold"]):
            clips.append((f, r["clip"], norm(r["gold"]), item(r["gold"])))
print(len(clips), "clips", file=sys.stderr)
out = open(Path(__file__).with_name("redecode_results.jsonl"), "w")
rows = []
t0 = time.time()
for f, clip, gold, gitem in clips:
    wav = EVAL / "audio" / clip
    a, b = decode(wav, PROD_PROMPT), decode(wav, SHOP_PROMPT)
    ia, ib = item(a), item(b)
    pick, probs = (ia or ib, None)
    if ia and ib and ia != ib:
        pick, probs = kev_pick([ia, ib])
    row = dict(clip=clip, split=f, gold_item=gitem, prod_prompt=a, shop_prompt=b, item_a=ia, item_b=ib, kev_pick=pick, kev_probs=probs)
    rows.append(row); out.write(json.dumps(row) + "\n")
out.close()
n = len(rows)
ok = lambda r, k: r[k] == r["gold_item"]
A = sum(ok(r, "item_a") for r in rows); B = sum(ok(r, "item_b") for r in rows); K = sum(ok(r, "kev_pick") for r in rows)
either = sum(ok(r, "item_a") or ok(r, "item_b") for r in rows)
held = [r for r in rows if r["gold_item"] not in IN_PROMPT]
print(f"clips {n}; decode time {time.time()-t0:.0f}s")
print(f"item right, prod prompt:      {A}/{n}")
print(f"item right, shopping prompt:  {B}/{n}")
print(f"right in either reading:      {either}/{n}")
print(f"Kev choosing between the two: {K}/{n}")
print(f"items NOT named in the shopping prompt ({len(held)}): prod {sum(ok(r,'item_a') for r in held)}, shopping {sum(ok(r,'item_b') for r in held)}, kev {sum(ok(r,'kev_pick') for r in held)}")
print("== clips where the two readings differ")
for r in rows:
    if r["item_a"] != r["item_b"]:
        mark = "kev OK " if ok(r, "kev_pick") else "kev NO "
        print(f"  {mark} gold={r['gold_item']!r:26} prod-prompt={r['item_a']!r:26} shop-prompt={r['item_b']!r:26} pick={r['kev_pick']!r}")
print("== clips wrong in both readings")
for r in rows:
    if r["item_a"] == r["item_b"] and not ok(r, "item_a"):
        print(f"  gold={r['gold_item']!r:26} both={r['item_a']!r:26} [{r['prod_prompt'][:70]}]")
