"""Kev-4B on the November 2026 Spotify failures: BBC ranker replay, a provider guess, and hand-made Spotify shortlists (.scratch/search-improvements/18 and 20).

Stdlib only. Needs Kev on the Studio: http://127.0.0.1:8009 (kev-ranker change).
Run: python3 kev_spotify_shortlist.py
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
    p = out["answers"]["r"]["probabilities"]
    top = sorted(p.items(), key=lambda kv: -kv[1])[:3]
    print(f"{tag:44s} {round(ms):4d}ms  " + "  ".join(f"{k[:40]}={v:.2f}" for k, v in top))
BBC_I = "Which BBC programme title genuinely matches what the user asked for? A wrong programme is worse than none."
BBC_N = "None of the listed titles genuinely matches what the user asked for"
print("== 1. BBC ranker replay: the title Gemma played, plus two fillers (prod instructions)")
cases = [
 ("billie eilish", "Miss Me? — Listen BILLIE EILISH!"),
 ("lola young", "Young Again"),
 ("generals and majors by xtc", "The World Tonight — Major Western powers condemn Israel's West Bank settlement project"),
 ("red red wine by ub40", "5 Live Science Podcast — Cyber attacks, red wine headaches and Parkinson’s disease"),
 ("fantastic by wham", "Not by the Playbook — A fantastic adventure"),
 ("night nurse", "Debate Night"),
 ("bob", "Travels with Bob"),
]
for qy, t in cases:
    out, ms = ask(f'The user asked to play: "{qy}"', BBC_I, [t, "Front Row", "The Food Programme"], BBC_N)
    show(qy, out, ms)
print("== 2. provider guess from the words alone")
for qy in ["billie eilish","lola young","generals and majors by xtc","red red wine by ub40","fantastic by wham","night nurse","david bowie","jamiroquai","ezra collective","the cure",
           "the archers","desert island discs","the food programme","monkey cage","in our time","woman's hour","the world at one","more or less","just a minute","the news","bob","front row","the infinite monkey cage","today programme"]:
    out, ms = ask(f'The user asked to play: "{qy}"', "Is this a request for music (a song, artist or album) or for a BBC radio programme or podcast?",
                  ["music", "BBC radio programme or podcast"], "Cannot tell")
    show(qy, out, ms)
SP_I = "Which Spotify result genuinely matches what the user asked for? A wrong result is worse than none."
SP_N = "None of the listed results genuinely matches what the user asked for"
print("== 3. Spotify shortlist across kinds (hand-made lists modelled on the logged picks)")
sp = [
 ("red red wine", ["album: Red Red Wine (EDM) — DJ Party Mix", "artist: Red Hot Chili Peppers", "track: Red Red Wine — UB40", "track: Red Red Wine — Neil Diamond", "playlist: Red Wine Dinner Jazz"]),
 ("red red wine by ub40", ["album: The Best Of UB40 Volume I — UB40", "track: Red Red Wine — UB40", "album: Red Red Wine (EDM) — DJ Party Mix", "track: Kingston Town — UB40"]),
 ("red red wine from u-ball", ["album: Sexy Sax Ballads: Date with Red Wine — Lovely Saxophone", "track: Red Red Wine — UB40", "track: Red Wine — Lil Wayne"]),
 ("night nurse", ["artist: Night Nurse", "track: Night Nurse — Gregory Isaacs", "album: Night Nurse — Gregory Isaacs", "track: Night Nurse — Dean Lewis"]),
 ("fantastic by wham", ["track: Club Fantastic Megamix — Wham!", "album: Fantastic — Wham!", "track: Wake Me Up Before You Go-Go — Wham!"]),
 ("this is wham", ["artist: Wham!", "playlist: This Is Wham!", "album: The Final — Wham!"]),
 ("the rolling stones", ["album: Sticky Fingers — The Rolling Stones", "artist: The Rolling Stones", "playlist: This Is The Rolling Stones"]),
 ("generals and majors by xtc", ["track: Generals and Majors — XTC", "track: Making Plans for Nigel — XTC", "album: Black Sea — XTC"]),
 ("love hold terrorist apart by joy division", ["track: Love Will Tear Us Apart — Joy Division", "track: Atmosphere — Joy Division", "album: Substance — Joy Division"]),
 ("purple monkey dishwasher by the beatles", ["track: Here Comes the Sun — The Beatles", "track: Let It Be — The Beatles", "album: Abbey Road — The Beatles"]),
 ("hard fork", ["show: Hard Fork", "track: Hard Fork — Some Band", "show: The Fork Report"]),
]
for qy, opts in sp:
    out, ms = ask(f'The user asked to play: "{qy}"', SP_I, opts, SP_N)
    show(qy, out, ms)
