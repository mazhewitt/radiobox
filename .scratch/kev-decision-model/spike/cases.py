"""Case sets for the Kev spike.

Provenance is recorded per case in `src`:
  - "prod"     : query AND candidate list taken from crates/radiobox-voice/tests/eval_corpus.rs
                 (lists mirror what the resolver returned on the Pi)
  - "prod-q"   : query from the Pi asked-vs-served table
                 (.scratch/search-improvements/README.md); candidate list authored here
  - "authored" : written for this spike from the documented contract

`accept` is the set of acceptable outcomes. "none" means a refusal.
"""

# ── Ranker ────────────────────────────────────────────────────────────────────

RANKER = [
    {"q": "pm", "cands": ["PM", "PM with Eddie Mair", "Today", "World at One"],
     "accept": ["PM"], "src": "prod"},
    {"q": "today", "cands": ["Today", "Today in Parliament", "Today's Tracks", "PM"],
     "accept": ["Today"], "src": "prod"},
    {"q": "the today programme", "cands": ["Farming Today", "Today", "Today in Parliament", "Newshour"],
     "accept": ["Today"], "src": "prod"},
    {"q": "miles david", "cands": ["Loose Ends", "Front Row", "Woman's Hour"],
     "accept": ["none"], "src": "prod"},
    {"q": "the charge of his death",
     "cands": ["Poetry Extra — The Charge of the Light Brigade", "In Our Time", "Great Lives"],
     "accept": ["Poetry Extra — The Charge of the Light Brigade", "none"], "src": "prod"},
    {"q": "food programme",
     "cands": ["The Food Programme", "Food and Drink", "Saturday Kitchen", "The Great British Bake Off"],
     "accept": ["The Food Programme"], "src": "prod"},
    {"q": "for my own correspondent",
     "cands": ["Correspondents' Look Ahead", "From Our Own Correspondent", "The Media Show", "Our Own People"],
     "accept": ["From Our Own Correspondent"], "src": "prod-q"},
    {"q": "the world this weekend",
     "cands": ["The World Tonight", "The World This Weekend", "Weekend", "The World at One"],
     "accept": ["The World This Weekend"], "src": "prod-q"},
    {"q": "the fit programme", "cands": ["FIT ज़िंदगी", "The Food Programme", "You and Yours"],
     "accept": ["The Food Programme", "none"], "src": "prod-q"},
    {"q": "nioni.", "cands": ["Newshour", "The Unbelievable Truth", "Nihal Arthanayake"],
     "accept": ["none"], "src": "prod-q"},
    {"q": "more or less",
     "cands": ["Less Is More", "More or Less: Behind the Stats", "More Than a Game", "Moral Maze"],
     "accept": ["More or Less: Behind the Stats"], "src": "prod-q"},
    {"q": "the archers", "cands": ["Archive on 4", "The Archers", "Ambridge Extra", "The Archers Omnibus"],
     "accept": ["The Archers"], "src": "authored"},
    {"q": "desert island disks",
     "cands": ["Island Stories", "Desert Island Discs", "Discs of the Year"],
     "accept": ["Desert Island Discs"], "src": "authored"},
    {"q": "definitely not a show", "cands": ["The Now Show", "Show Me the Money", "Not the Nine O'Clock News"],
     "accept": ["none"], "src": "authored"},
    {"q": "in our time", "cands": ["In Touch", "Our Time Is Now", "In Our Time", "Time Travellers"],
     "accept": ["In Our Time"], "src": "authored"},
    {"q": "the news quiz", "cands": ["Newsbeat", "The Now Show", "The News Quiz", "Quiz Night"],
     "accept": ["The News Quiz"], "src": "authored"},
    {"q": "kermode and mayo",
     "cands": ["The Film Programme", "Kermode and Mayo's Film Review", "Mayo on 2"],
     "accept": ["Kermode and Mayo's Film Review"], "src": "authored"},
    {"q": "woman's our", "cands": ["Our Woman in Havana", "Woman's Hour", "Weekend Woman's Hour"],
     "accept": ["Woman's Hour"], "src": "authored"},
    {"q": "taylor swift", "cands": ["Swift Justice", "The Tailor of Gloucester", "Front Row"],
     "accept": ["none"], "src": "authored"},
    {"q": "something nice", "cands": ["Something Understood", "Nice Work", "Pick of the Week"],
     "accept": ["none"], "src": "authored"},
    {"q": "just a minute", "cands": ["A Minute to Midnight", "Just a Minute", "The Minute Waltz"],
     "accept": ["Just a Minute"], "src": "authored"},
    {"q": "the infinite monkey cage",
     "cands": ["The Infinite Monkey Cage", "Monkey Business", "Infinite Possibilities"],
     "accept": ["The Infinite Monkey Cage"], "src": "authored"},
]

# ── Follow-up decider ─────────────────────────────────────────────────────────
# Replies the ASR-first pre-check handles in prod (stop / dismissal / courtesy)
# never reach the decider and are not included.

OPEN_PROMPT = "I didn't find that BBC content. What would you like to play?"


def _pick_from(labels):
    if len(labels) == 2:
        listing = f"{labels[0]} or {labels[1]}"
    else:
        listing = f"{', '.join(labels[:-1])}, or {labels[-1]}"
    return f"I'm not sure. Did you mean {listing}?"


_TODAY = [("p_today", "Today"), ("p_tip", "Today in Parliament"), ("p_farming", "Farming Today")]
_MORE = [("p_mol", "More or Less"), ("p_lo", "Less Ordinary")]
_FOOD = [("p_foodprog", "The Food Programme"), ("p_foodchain", "The Food Chain")]


def _closed(cands, reply, expect):
    return {"kind": "closed", "cands": cands, "prompt": _pick_from([l for _, l in cands]),
            "reply": reply, "expect": expect, "src": "authored"}


def _open(reply, expect, src="authored"):
    return {"kind": "open", "cands": [], "prompt": OPEN_PROMPT, "reply": reply, "expect": expect, "src": src}


DECIDER = [
    # open prompt: command / unrelated
    _open("BBC Radio 4.", "command", src="prod"),          # the documented flip case (clarify e2e)
    _open("Play More or Less.", "command"),
    _open("More or Less.", "command"),
    _open("Desert Island Discs.", "command"),
    _open("Play the Archers.", "command"),
    _open("Radio Six Music.", "command"),
    _open("What's the weather?", "command"),
    _open("Set a timer for five minutes.", "command"),
    _open("The cat sat on the mat.", "unrelated", src="prod"),   # clarify e2e class 4
    _open("Did you put the bins out?", "unrelated"),
    _open("He said he'd call back later.", "unrelated"),
    _open("I don't know what it's called.", "unrelated"),
    _open("The pasta's nearly done.", "unrelated"),
    # closed prompt: answer:<id> / command / unrelated
    _closed(_TODAY, "Today.", "answer:p_today"),
    _closed(_TODAY, "Today in Parliament.", "answer:p_tip"),
    _closed(_TODAY, "Farming Today, please.", "answer:p_farming"),
    _closed(_TODAY, "The first one.", "answer:p_today"),
    _closed(_TODAY, "The second one.", "answer:p_tip"),
    _closed(_TODAY, "The last one.", "answer:p_farming"),
    _closed(_TODAY, "Play Radio 6 Music.", "command"),
    _closed(_TODAY, "What's the weather?", "command"),     # the known gap: archive/follow-up-window-real-command-discarded
    _closed(_TODAY, "Set a timer for ten minutes.", "command"),
    _closed(_TODAY, "The cat sat on the mat.", "unrelated"),
    _closed(_TODAY, "Did you feed the cat?", "unrelated"),
    _closed(_MORE, "More or Less.", "answer:p_mol"),
    _closed(_MORE, "Less Ordinary.", "answer:p_lo"),
    _closed(_MORE, "The first one.", "answer:p_mol"),
    _closed(_MORE, "Add milk to the shopping list.", "command"),
    _closed(_MORE, "I said he'd be late again.", "unrelated"),
    _closed(_FOOD, "The Food Chain.", "answer:p_foodchain"),
    _closed(_FOOD, "Food Programme.", "answer:p_foodprog"),
    _closed(_FOOD, "The second one.", "answer:p_foodchain"),
    _closed(_FOOD, "Turn the kitchen lights on.", "command"),
    _closed(_FOOD, "Yeah, it's in the fridge.", "unrelated"),
]

# ── Picker (LLM leg) ──────────────────────────────────────────────────────────
# Ids + descriptions copied from each skill's `description()`; the fallthrough
# line is the one `Picker::from_refs` appends.

PICKER_SKILLS = [
    ("weather", "weather forecasts and current conditions for the household's location"),
    ("bbc", "play BBC radio — live stations like Radio 4 or 6 Music, named programmes like PM or More or Less, and free-text catalogue searches"),
    ("timer", "kitchen-style countdown timers — set, cancel, pause, resume, extend, or query the running timer"),
    ("shopping-list", "add items to the household shopping list"),
    ("control_lights", "control configured lighting zones (kitchen, balcony): on/off, plus colour / white tone / scene on colour-capable (Hue) zones"),
    ("maths", "quick arithmetic and unit conversions (calculate, convert)"),
    ("waste-collection", "household waste-collection schedule — cardboard, paper, refuse, green waste, Christmas tree, leaves, Mr. Green private pickup"),
]
PICKER_FALLTHROUGH = (
    "llm_fallthrough",
    "anything that doesn't fit the above: playback control (pause / resume / stop / louder / quieter / next / previous), now-playing queries, stop-everything, or any utterance whose intent is unclear",
)


def picker_class_for_tool(tool):
    """train_picker.rs `skill_for_tool`, plus control_lights (advertised to the LLM picker)."""
    table = {
        "weather_query": "weather",
        "play_live_radio": "bbc", "play_audio": "bbc", "search_bbc_sounds": "bbc",
        "start_timer": "timer", "cancel_timer": "timer", "pause_timer": "timer",
        "resume_timer": "timer", "extend_timer": "timer", "query_timer": "timer",
        "add_to_shopping_list": "shopping-list",
        "calculate": "maths", "convert": "maths",
        "waste_collection_query": "waste-collection",
        "control_lights": "control_lights",
    }
    if tool in ("weather", "bbc", "timer", "shopping-list", "maths", "waste-collection"):
        return tool
    return table.get(tool, "llm_fallthrough")
