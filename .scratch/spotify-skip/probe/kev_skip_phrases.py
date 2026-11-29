"""Kev-4B asked which playback action a short utterance means, zero-shot (.scratch/spotify-skip/02). Also holds two shopping probes that were run first.

Stdlib only. Needs Kev on the Studio: http://127.0.0.1:8009 (kev-ranker change).
Run: python3 kev_skip_phrases.py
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
def show(tag, out, ms):
    a = out["answers"]["r"]; p = a["probabilities"]
    top = sorted(p.items(), key=lambda kv: -kv[1])[:3]
    print(f"{tag:55s} {round(ms):4d}ms  " + "  ".join(f"{k[:28]}={v:.2f}" for k, v in top))
print("== B1 shopping plausibility (yes/no as choice)")
for item in ["that", "chenith", "cheddar", "oat milk", "zopf", "it", "kitchen roll", "the", "rivella", "gruyere", "bin bags", "tomorrow", "chick peace", "chickpeas"]:
    out, ms = ask(f'The speech recogniser heard: "add {item} to the shopping list"',
                  "Is the item a real thing a household would buy, or a mishearing?",
                  ["real item", "mishearing"])
    show(item, out, ms)
print("== B2 shopping: which known item was meant")
vocab = ["cheddar", "chicken", "chives", "cherries", "chorizo", "oat milk", "butter"]
for heard in ["chenith", "that", "cheddar", "jeddah", "old milk", "bananas"]:
    out, ms = ask(f'The speech recogniser heard: "add {heard} to the shopping list"',
                  "Which item from the family's usual shopping did the speaker most likely say? Choose none if it is something else.",
                  vocab, "None of these; the item is something else")
    show(heard, out, ms)
print("== C skip: noisy short utterance while music plays")
acts = ["next track", "previous track", "pause", "stop", "volume up", "volume down", "restart this track"]
for heard in ["skip song", "skip", "skit", "skip some", "next one", "nexon", "this song is rubbish", "not this one", "go back one", "thank you", "skip this track please", "keep going"]:
    out, ms = ask(f'Music is playing on Spotify. The speech recogniser heard: "{heard}"',
                  "Which playback action did the speaker ask for? Choose none if it is not one of these.",
                  acts, "None of these actions")
    show(heard, out, ms)
