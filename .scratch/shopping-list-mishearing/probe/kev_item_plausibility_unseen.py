"""Check the 'real item or mishearing' threshold on items it was not read off
(.scratch/shopping-list-mishearing/02, build notes).

100 plausible items the box has never sent (UK and Swiss supermarket, chemist,
DIY, with brand and German names) and 40 realistic mishearings of shopping
items, written by hand on 2026-11-30 before any of them was scored. Same
question and options as variant A in kev_item_plausibility.py.

Stdlib only. Needs Kev on the Studio: http://127.0.0.1:8009
Run: python3 kev_item_plausibility_unseen.py
"""
import json, time, urllib.request

URL = "http://127.0.0.1:8009/v1/systemone"
INS = "Is the item a real thing a household would buy, or a mishearing?"
OPTS = ["real item", "mishearing"]

GOOD = """milk; bread; sourdough loaf; bananas; apples; blueberries; frozen peas; spinach; broccoli; cucumber;
avocados; mushrooms; sweet potatoes; leeks; celery; fresh coriander; basil; greek yoghurt; double cream; creme fraiche;
halloumi; mozzarella; gruyere; emmental; quark; rivella; ovomaltine; aromat; cervelat; landjaeger;
bratwurst; rosti; spaetzle; zopf; birchermuesli; maggi; thomy mustard; marmite; weetabix; digestive biscuits;
hobnobs; yorkshire tea; earl grey tea; ground coffee; nespresso capsules; orange juice; apple juice; sparkling water; red wine; prosecco;
beer; peanut butter; honey; raspberry jam; nutella; plain flour; self-raising flour; caster sugar; icing sugar; vanilla extract;
cocoa powder; dark chocolate; chocolate chips; almonds; walnuts; raisins; couscous; quinoa; spaghetti; lasagne sheets;
soy sauce; sesame oil; fish sauce; curry paste; tinned chickpeas; kidney beans; sweetcorn; passata; pesto; stock cubes;
washing up liquid; laundry detergent; fabric softener; kitchen roll; cling film; sandwich bags; sponges; hand soap; shampoo; toothpaste;
ibuprofen; paracetamol; plasters; sun cream; aa batteries; light bulbs; duct tape; wd-40; wood glue; cat food""".replace("\n", " ").split("; ")

# heard -> what was meant
BAD = {
    "all milk": "oat milk", "goat mill": "oat milk", "better": "butter", "bother": "butter",
    "x": "eggs", "legs": "eggs", "cheddah": "cheddar", "shed are": "cheddar",
    "on yens": "onions", "union": "onions", "all of oil": "olive oil", "i live oil": "olive oil",
    "bin back": "bin bags", "been bags": "bin bags", "night real gloves": "nitrile gloves",
    "pass at her": "passata", "bass mighty rice": "basmati rice", "charlotte's": "shallots",
    "holy me": "halloumi", "who me": "hummus", "home us": "hummus", "the cat owes": "avocados",
    "sour though": "sourdough", "current": "coriander", "leaks in salary": "leeks and celery",
    "grew yeah": "gruyere", "rusty": "rosti", "spat slay": "spaetzle", "oval team": "ovomaltine",
    "york sure t": "yorkshire tea", "kitchen role": "kitchen roll", "clean film": "cling film",
    "washing a liquid": "washing up liquid", "para see them all": "paracetamol",
    "i be profane": "ibuprofen", "plus as": "plasters", "son cream": "sun cream",
    "a a bat trees": "aa batteries", "it": "(the item was lost)", "the": "(the item was lost)",
}


def p_real(item):
    body = {"model": "kev-latest", "state": f'The speech recogniser heard: "add {item} to the shopping list"',
            "questions": {"r": {"type": "choice", "instructions": INS, "criteria": {o: None for o in OPTS}}}}
    req = urllib.request.Request(URL, json.dumps(body).encode(), {"content-type": "application/json"})
    return json.load(urllib.request.urlopen(req, timeout=10))["answers"]["r"]["probabilities"][OPTS[0]]


t = time.time()
good = {i: p_real(i) for i in GOOD}
bad = {i: p_real(i) for i in BAD}
ms = (time.time() - t) * 1000 / (len(good) + len(bad))
print(f"{len(good)} good, {len(bad)} misheard, {ms:.0f} ms a call")
for th in (0.3, 0.4, 0.5, 0.6):
    print(f"hold when p(real)<{th}: good held {sum(p < th for p in good.values())}/{len(good)}  "
          f"misheard caught {sum(p < th for p in bad.values())}/{len(bad)}")
print("good, lowest 15:", ", ".join(f"{i}={p:.2f}" for i, p in sorted(good.items(), key=lambda kv: kv[1])[:15]))
print("misheard, by score:", ", ".join(f"{i}={p:.2f}" for i, p in sorted(bad.items(), key=lambda kv: kv[1])))
