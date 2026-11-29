"""Re-examine a heard shopping item: what would a household most likely have said?

Asks the prod Gemma (gemma4:e4b-nvfp4 on the Studio's Ollama, temperature 0,
think off) to rewrite each item the Pi sent, 2026-08-31 to 2026-11-29, as the
thing most likely meant, or to leave it alone. Scores: good items left unchanged,
misheard items repaired to what was meant (known from the retry or the family's
reply). See ../02-check-the-item-before-sending.md.

Stdlib only. Run: python3 gemma_item_reexamine.py [ollama model]
"""
import json, re, sys, time, urllib.request

MODEL = sys.argv[1] if len(sys.argv) > 1 else "gemma4:e4b-nvfp4"
SYSTEM = (
    "A family in Switzerland (they speak English, shop at Migros and Coop) adds things to a "
    "shared shopping list by voice. The speech recogniser sometimes mishears the item. "
    "You are given the item as heard. Decide what the person most likely said: something a "
    "household would buy in a supermarket, chemist or DIY shop that SOUNDS like the heard text. "
    "If the heard text is already a real thing to buy, return it unchanged. Keep quantities and "
    "sizes. If it is not a thing (a pronoun, a name, noise) and nothing that sounds like it fits, "
    "return unknown. Reply with JSON only: {\"item\": \"...\", \"changed\": true|false}."
)
GOOD = """feta cheese; baked beans; bacon; risotto rice; unrefined sugar; eggs; toilet cleaner; boxes of tissues; tinned salmon; baking paper; tomatoes; sweet peppers; butter; toilet paper; oats; oat milk; ginger; red lentils; dishwasher powder; olives; parmesan; cheddar; tissues; elderflower syrup; mayonnaise; onions; sweet peppers and courgettes; shallots; lemons; coconut oil; pasta; sardines; tuna; lime pickle; spring onions; olive oil; ketchup and mayonnaise; canned chickpeas; salt; oyster sauce; chilli flakes; foil; dog sausages; dishwasher salt; jasmine rice; coconut milk; oats milk; fennel tea; carrots; bin bag stickers; rigatoni; apple vinegar; magnesium; cherry tomatoes; chicken stock; tinned tomatoes and non-alcoholic fizz; worcestershire sauce; potato; mincemeat; spelt flakes; green beans and ginger separately; potatoes; chicken; nitrile gloves; tomato paste; limes; ketchup; rapeseed oil; tonic water; gin; fresh yeast; baking powder; 2x coconut milk; desiccated coconut; barley; sumac; garlic; m&m's; cinnamon""".split("; ")
# heard -> what was meant (regex over the answer), or None when the text holds no trace of it
BAD = {
    "mini-coques": r"mini[- ]?cokes?",
    "large night trail gloves": r"nitrile",
    "all kid food": r"orchid",
    "vsco's cloth": r"viscose",
    "potter": r"butter",
    "chenith": r"cheddar",
    "lots": r"shallots",
    "tim tomatoes": r"tin(ned)? tomatoes",
    "ivar": r"ajvar",
    "whole milch": r"whole milk|vollmilch",
    "advin bags": r"bin bags",
    "posata": r"passata",
    "marcy rice": r"basmati",
    "pre-lentals": r"lentils",
    # no trace of the item in the text: the right answer is "unknown"
    "weeknd": None, "boxes to the show.": None, "erin": None, "me": None, "that": None,
}

def ask(heard):
    body = {"model": MODEL, "stream": False, "think": False, "options": {"temperature": 0, "num_predict": 60}, "format": "json",
            **({} if MODEL == "gemma4:e4b-nvfp4" else {"keep_alive": "2m"}),  # do not leave a big model resident beside prod
            "messages": [{"role": "system", "content": SYSTEM},
                         {"role": "user", "content": f'Heard: "{heard}"'}]}
    req = urllib.request.Request("http://127.0.0.1:11434/api/chat", json.dumps(body).encode(),
                                 {"content-type": "application/json"})
    t = time.time()
    try:
        txt = json.load(urllib.request.urlopen(req, timeout=30))["message"]["content"]
    except Exception as e:
        return f"<error: {type(e).__name__}>", (time.time() - t) * 1000
    ms = (time.time() - t) * 1000
    txt = re.sub(r"^```(?:json)?|```$", "", txt.strip(), flags=re.M).strip()
    try:
        return json.loads(txt).get("item", "").strip().lower(), ms
    except Exception:
        return f"<unparsed: {txt[:60]}>", ms

times = []
print(f"model {MODEL}\n== misheard items")
fixed = unknown_ok = 0
for heard, want in BAD.items():
    got, ms = ask(heard); times.append(ms)
    if want is None:
        ok = got == "unknown"; unknown_ok += ok
    else:
        ok = bool(re.search(want, got)); fixed += ok
    print(f"  {'OK ' if ok else 'NO '} {heard:28s} -> {got:28s} (meant: {want or 'not recoverable -> unknown'})")
n_fix = sum(1 for w in BAD.values() if w); n_unk = len(BAD) - n_fix
print(f"  repaired {fixed}/{n_fix}; said unknown for the unrecoverable {unknown_ok}/{n_unk}")
print("== good items (must come back unchanged)")
changed = []
for it in GOOD:
    got, ms = ask(it); times.append(ms)
    if got != it.lower():
        changed.append((it, got))
for it, got in changed:
    print(f"  CHANGED {it} -> {got}")
print(f"  unchanged {len(GOOD) - len(changed)}/{len(GOOD)}")
times.sort()
print(f"latency ms: median {times[len(times)//2]:.0f}, p90 {times[int(len(times)*0.9)]:.0f}, max {times[-1]:.0f}")
