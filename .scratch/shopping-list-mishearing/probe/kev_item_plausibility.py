"""Kev-4B as a 'real item or mishearing' judge over every shopping item the Pi sent, 2026-08-31 to 2026-11-29 (.scratch/shopping-list-mishearing/02).

Stdlib only. Needs Kev on the Studio: http://127.0.0.1:8009 (kev-ranker change).
Run: python3 kev_item_plausibility.py
"""
import json, sys, urllib.request, time
URL = "http://127.0.0.1:8009/v1/systemone"
def ask(state, instructions, options, none_desc=None, qtype="choice"):
    crit = {o: None for o in options}
    if none_desc: crit["none"] = none_desc
    body = {"model": "kev-latest", "state": state,
            "questions": {"r": {"type": qtype, "instructions": instructions, "criteria": crit}}}
    t = time.time()
    req = urllib.request.Request(URL, json.dumps(body).encode(), {"content-type": "application/json"})
    out = json.load(urllib.request.urlopen(req, timeout=10))
    ms = (time.time() - t) * 1000
    return out, ms
good = """feta cheese; baked beans; bacon; risotto rice; unrefined sugar; eggs; toilet cleaner; boxes of tissues; tinned salmon; baking paper; tomatoes; sweet peppers; butter; toilet paper; oats; oat milk; ginger; red lentils; dishwasher powder; olives; parmesan; cheddar; tissues; elderflower syrup; mayonnaise; onions; sweet peppers and courgettes; shallots; lemons; coconut oil; pasta; sardines; tuna; lime pickle; spring onions; olive oil; ketchup and mayonnaise; canned chickpeas; salt; oyster sauce; chilli flakes; foil; dog sausages; dishwasher salt; jasmine rice; coconut milk; oats milk; fennel tea; carrots; bin bag stickers; rigatoni; apple vinegar; magnesium; cherry tomatoes; chicken stock; tinned tomatoes and non-alcoholic fizz; worcestershire sauce; potato; mincemeat; spelt flakes; green beans and ginger separately; potatoes; chicken; nitrile gloves; tomato paste; limes; ketchup; rapeseed oil; tonic water; gin; fresh yeast; baking powder; 2x coconut milk; desiccated coconut; barley; sumac; garlic; m&m's; cinnamon""".split("; ")
bad_clear = ["weeknd","mini-coques","pre-lentals","boxes to the show.","lots","large night trail gloves","erin","all kid food","vsco's cloth","potter","me","that","chenith"]
bad_prob = ["tim tomatoes","ivar","whole milch","advin bags","posata","marcy rice"]
unsure = ["bacon block","three lentils","pet cleaner"]
variants = {
 "A": ("Is the item a real thing a household would buy, or a mishearing?", ["real item","mishearing"]),
 "B": ("A family in Switzerland adds things to a shared shopping list by voice. Is the item heard a real product they could buy in a supermarket or chemist, or did the recogniser mishear it?", ["real product","misheard"]),
}
for name,(ins,opts) in variants.items():
    res = {}
    for grp,items in (("good",good),("bad_clear",bad_clear),("bad_prob",bad_prob),("unsure",unsure)):
        for it in items:
            out,_ = ask(f'The speech recogniser heard: "add {it} to the shopping list"', ins, opts)
            res[(grp,it)] = out["answers"]["r"]["probabilities"][opts[0]]
    print(f"== variant {name}")
    for th in (0.3,0.4,0.5,0.6):
        fg = sum(1 for (g,i),p in res.items() if g=="good" and p<th)
        cb = sum(1 for (g,i),p in res.items() if g=="bad_clear" and p<th)
        pb = sum(1 for (g,i),p in res.items() if g=="bad_prob" and p<th)
        print(f"  flag when p(real)<{th}: good flagged {fg}/{len(good)}  clear-bad caught {cb}/{len(bad_clear)}  probable-bad caught {pb}/{len(bad_prob)}")
    print("  good items scored lowest:", ", ".join(f"{i}={p:.2f}" for (g,i),p in sorted(res.items(), key=lambda kv: kv[1]) if g=="good")[:420])
    print("  bad items:", ", ".join(f"{i}={p:.2f}" for (g,i),p in res.items() if g!="good"))
