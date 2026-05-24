## Context

Today's weather skill is location-blind on the wire. `weather_query` carries only a `horizon`; `dispatch_weather` reads `ctx.state.preferences.weather.location` and calls `WeatherClient::fetch(lat, lon, horizon, name)`. The prose-composition layer is *already* location-agnostic — it relies entirely on the `Forecast.location_name` string passed in. Everything downstream of "I have lat/lon and a name" works for any location today; the gap is purely in extraction + coordinate resolution.

Routing has two relevant paths:

```
       (audio / ASR-degraded / picker-failure path)
                    ▼
   aggregator  ── tool union, WEATHER_PROMPT_FRAGMENT, big system prompt
       │
       └────► dispatch_weather

       (primary kitchen path, picker_enabled=true)
                    ▼
   picker  ──► WeatherSkill::dispatch
                    │
                    └─ scoped LLM call: WEATHER_SCOPED_SYSTEM_PROMPT + [weather_query] only
                          │
                          └────► dispatch_weather
```

Both paths converge in `dispatch_weather`. Both prompts must teach the model the new location rule; missing either path silently breaks one of them.

Open-meteo provides a free geocoding endpoint (`https://geocoding-api.open-meteo.com/v1/search`) using the same OpenStreetMap-derived dataset as the forecast API. No API key, no documented rate limit for non-commercial use, returns lat/lon + canonical name + country code + population. Sample latency: server-side ~0.3 ms generation; full RTT from a Swiss residential connection ~150–600 ms typical.

## Goals / Non-Goals

**Goals:**
- Voice-readable per-query location override: "what's the weather in Flims" returns Flims's forecast.
- Default-location queries behave exactly as today (Küsnacht).
- Failure modes are honest: unknown places produce a polite "I couldn't find <X>"; no silent fallback to a default location.
- No user-perceptible latency penalty on the happy path.
- Both routing paths (picker-scoped and aggregator) reach the new behaviour.
- Activation records carry enough information to debug per-query location resolution decisions.

**Non-Goals:**
- Voice-writeable default location ("remember Bern as my home"). Rejected in `weather-skill`'s design.md, single-household installation.
- Persistent location alias list, "favourites", or any user-editable place dictionary.
- Multi-location forecasts in one query ("weather in Flims and Lugano"). Tool schema is single-string; spelling this out is straightforward but out of scope here.
- Country-bias list editing via voice; bias lives in `preferences.json` only.
- Internationalising the failure template; English only matches the rest of the speech surface.

## Decisions

### 1. Plumb `location` as an `Option<String>` through the existing wire layers

The orchestrator already has a clean lift between voice tool-call → typed `Command` → `ResolvedPlayable` → dispatcher. Adding `location: Option<String>` to each is mechanical:

```rust
// crates/radiobox-common/src/tool_schemas.rs
pub struct WeatherQueryArgs {
    pub horizon: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    pub heard_text: String,
}

// crates/radiobox-voice/src/types.rs
Command::WeatherQuery { horizon, location: Option<String>, heard_text }
ResolvedPlayable::WeatherQuery { horizon, location: Option<String> }
```

**Alternative considered**: route location resolution through a separate sibling tool (e.g. `weather_query_at(location, horizon)`). Rejected — Gemma stays simpler with one tool, and the dispatcher already demuxes on `ResolvedPlayable` so the cost of an extra Option field is one match arm wider.

### 2. Geocoder is a sibling of `WeatherClient`, not a layer on top

```
crates/radiobox-orchestrator/src/weather_client.rs
├── WeatherClient::fetch(lat, lon, horizon, name) → Forecast
└── Geocoder::resolve(name) → GeocodeOutcome      (NEW)
```

`Geocoder` owns its own `reqwest::Client` (separate timeout — 1 s per attempt is enough; geocoding is fast or it's broken), its own in-memory cache, and its own `OPEN_METEO_GEOCODING_BASE_URL` override env var for tests, mirroring `OPEN_METEO_BASE_URL`.

Cache shape:

```rust
struct GeocodeHit {
    lat: f64,
    lon: f64,
    canonical_name: String,
}

struct Geocoder {
    http: reqwest::Client,
    base_url: String,
    bias: Vec<String>, // ISO-3166-1 alpha2 codes
    cache: Mutex<HashMap<String, Option<GeocodeHit>>>, // key = name.to_lowercase().trim()
}
```

Cache value is `Option<GeocodeHit>` so we negative-cache "no such place" too — otherwise a user repeatedly asking for an obvious mistranscription would hit the network every time. Negative cache lives for the process lifetime; in a kitchen rig that's days at most, which is fine.

Pre-seed at construction:

```rust
geocoder.prime(&prefs.weather.location.name, lat, lon, canonical);
```

So the default-location path never geocodes.

**Alternative considered**: lazy geocode of the default location too, no pre-seed. Rejected — wastes one external call per process start and means a cold-network bootstrap could make default-location queries fail. Pre-seed is one line and removes a dependency.

### 3. Country-bias + global-fallback resolution policy

Algorithm given `name`:

```
1. cache.get(name) → return cached hit/miss
2. GET .../search?name=<name>&count=5&language=en
3. if HTTP error or empty results:
     cache[name] = None
     return None  (caller speaks "I couldn't find <name>")
4. pick = results[0]
   for each r in results:
       if r.country_code ∈ bias_list:
           pick = r ; break
5. cache[name] = Some(GeocodeHit { lat: pick.latitude, lon: pick.longitude,
                                    canonical_name: pick.name })
6. return Some(hit)
```

Bias defaults to `["CH","DE","IT","FR","AT"]` (Switzerland + immediate Schengen neighbours). Verified empirically:

| Query | bias hit? | Result | Notes |
|---|---|---|---|
| `Flims` | yes (CH @ results[0]) | Flims, CH ✓ | |
| `Lugano` | yes | Lugano, CH ✓ | |
| `Springfield` | no | Springfield, MO, US ← global fallback | acceptable silent wrong-ish |
| `London` | no | London, GB | global fallback to results[0] |
| `New York` | no | New York, US | global fallback to results[0] |
| `Paris` | yes (FR @ results[0]) | Paris, FR ✓ | |

**Alternative considered**: strict bias only, speak "I couldn't find Springfield" for off-bias places. Rejected by the user: London / New York are real asks; the silent-wrong-ish failure mode for Springfield is rare enough to accept.

**Alternative considered**: per-request `countryCode` filter (one request per country in the bias list). Rejected — N requests on every miss, more latency, and the response-side filter is one cheap loop over 5 results.

### 4. Use the canonical name in spoken prose, not the user's spoken string

The geocoder returns the canonical place name as `results[i].name`. We pass that into `Forecast.location_name`; the prose prompt already says "Mention the location by name", so Gemma will use whatever string we hand it.

This corrects ASR mistranscriptions transparently — "what's the weather in Loogarno" → ASR may emit "Loogarno", geocoder returns canonical `"Lugano"`, prose says "in Lugano today...". Cost: occasionally the canonical form is more specific than the user expects ("Flims-Dorf" instead of "Flims"); in practice the canonical for the kind of place names a household says is usually the bare town name (verified for Flims, Lugano, Paris, London).

**Alternative considered**: pass the user's spoken string through. Rejected — silent ASR errors would speak made-up place names confidently ("the weather in Loogarno today is..."). Worse failure mode than a slightly-too-precise canonical.

**Alternative considered**: use canonical only when string-distance from user input is small. Rejected as premature optimisation; revisit only if "Flims-Dorf"-style cases become a real complaint.

### 5. Geocode runs in parallel with the `weather_fetching` interstitial

Existing dispatch order is:

```rust
// dispatch_weather, today:
if channel == Voice { satellite.play_canned("weather_fetching").await; }  // ~50 ms over LAN
let forecast = weather_client.fetch(lat, lon, horizon, &name).await;       // ~700 ms+
```

After this change:

```rust
let geocode_fut: Option<_> = location.as_deref().map(|n| geocoder.resolve(n));
if channel == Voice {
    let interstitial = satellite.play_canned("weather_fetching");
    // dispatch both concurrently; geocode usually wins easily
    let (_, geocode) = tokio::join!(interstitial, async {
        match geocode_fut { Some(f) => f.await, None => Ok(None) }
    });
} else {
    // No interstitial on Say/WhatsApp; geocode serially.
}
```

The interstitial dispatch is fire-and-forget over LAN; it almost always returns 202 in <100 ms. Cold geocoder fetch is 150–600 ms typical, ~1 s worst case before timeout. They overlap entirely on the wire.

**Alternative considered**: pre-emit the interstitial earlier (before `dispatch_weather` even fires). Rejected — it's the dispatcher's call when to acknowledge, and `weather_fetching` semantics depend on it being right before the fetch.

### 6. Failure template parity with existing path

Open-meteo fetch failure already speaks `"I couldn't reach the weather service for <loc> just now."` Geocode failure adds a *single* parallel template: `"I couldn't find <name>."` Both fall through the same `dispatch_confirmation` seam on the Voice channel; `/say` and WhatsApp callers get the same string in their response body.

HTTP error and empty-results collapse to the same failure path. The user doesn't care about the distinction — what matters is "we tried and don't know about that place".

### 7. Outcome envelope records the *served* canonical name

```jsonc
// On success
{
  "command": "weather_query",
  "state": "ok",
  "horizon": "today",
  "location": "Lugano",            // canonical served location
  "spoken": "...",
  "forecast": { ... }
}
activation_args: { "horizon": "today", "location": "Lugano" }

// On geocode failure
{
  "command": "weather_query",
  "state": "geocode_failed",       // NEW state value
  "horizon": "today",
  "location_requested": "Tweedlebumph",  // what we tried
  "spoken": "I couldn't find Tweedlebumph."
}
activation_args: { "horizon": "today", "location": null }
```

Default-location queries (no `location` in tool call) keep producing the existing envelope shape, with `location` = Küsnacht.

**Alternative considered**: record both the user-spoken string and the canonical separately for forensic debugging. Rejected — `heard_text` already captures the verbatim utterance; redundant.

### 8. Picker corpus update is in scope

The skill picker today is trained on weather phrasings without place names ("what's the weather", "is it going to rain"). Adding `location` to the tool schema is necessary but insufficient if the picker never routes location-bearing weather utterances to the weather skill. Couple to the in-progress [`picker-classifier-corpus-growth`](../../../.scratch/picker-classifier-corpus-growth/) work: add 5–10 rows of the shape "weather in <place>" / "<place> weather" / "is it raining in <place>" to `picker_aug.csv` so the classifier learns the pattern, per memory [`feedback_picker_corpus_actual_family_phrasings`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/feedback_picker_corpus_actual_family_phrasings.md) (synthetic rows OK).

## Risks / Trade-offs

- **Risk: geocoder returns a wildly wrong place for a fuzzy match.** "Flims" returned "Flimston" in Wales as result[1]. → Mitigation: country bias + results[0] preference makes population-rank dominate; we'd need to misspell *and* hit a non-bias country *and* have the bad result outrank the right one. None of the spot-checked queries do this.

- **Risk: open-meteo geocoding endpoint goes down.** Geocoder fetch fails → all per-query location asks speak "I couldn't find X". Default-location asks unaffected (pre-seeded cache hit). → Mitigation: same provider already runs the forecast API. If both are down, weather is already broken; if only geocoding is down, the failure surface is narrow.

- **Risk: ASR-driven place-name mistranscriptions.** Most-likely failure mode: "Lugano" → "Lugarno". Geocoder probably fails (no Lugarno in CH bias list, results[0] global might be something irrelevant). → Mitigation: speak "I couldn't find Lugarno" — user repeats the query. Better than silent wrong forecast.

- **Risk: latency budget violation on cold geocode + slow open-meteo.** Worst case: 1 s geocode timeout + 6.3 s open-meteo retry budget = 7.3 s. The interstitial buys ~50 ms of cover, not seconds. → Mitigation: 1 s geocode timeout is hard-capped; one retry on transient failure (matching `WeatherClient` policy) but the geocoder is normally far faster than the forecast call, so two consecutive geocoder failures imply the endpoint is down — same surface as "can't find place".

- **Risk: picker misroutes location-bearing weather phrasings.** Without corpus rows, the classifier may send "weather in Lugano" to the aggregator anyway, where the prompt fragment will still extract `location`. So picker failure degrades to aggregator success — no user-visible regression, but loses the latency benefit of the scoped path. → Mitigation: add the corpus rows (Task 9 below).

- **Trade-off: canonical name vs spoken name in prose.** Picked canonical; the cost is "Flims-Dorf" when user said "Flims". Acceptable for typical Swiss-village granularity; revisit if it surfaces in real activations.

- **Trade-off: in-memory cache only.** A process restart re-fetches the household's most-asked places. Acceptable: orchestrator restarts are rare in steady state (Quadlet supervises), and the warm-cache wallclock saving over a single fetch is sub-second.

## Migration plan

No data migration. Wire-compat is preserved because `location` is optional — older callers (none in production, but tests etc.) continue to work. Activation records gain an optional `location` field; readers must tolerate older records without it (already the convention in `crates/radiobox-orchestrator/src/activations.rs`).

Deploy order:
1. Ship the wire changes (steps 1–4 in tasks.md) — backwards compatible.
2. Update prompts (step 5) — picker + aggregator pick up new behaviour.
3. Pre-seeded geocoder construction wires into `ServerState::new` (step 6).
4. Eval-corpus WAVs added (step 8) — non-blocking; can ship anytime after the wire is in.

Rollback: a single revert restores prior behaviour. Cache state is in-process so there's nothing to clean up.

## Open Questions

- **Should the bias list be configurable per-user, or just a build-time constant?** Decision: configurable via `preferences.json` (`geocode_country_bias`) so a future Pi deployment in a different country doesn't need code change. Default is `["CH","DE","IT","FR","AT"]`.
- **Canonical-vs-spoken name for prose:** decision recorded above (canonical). Worth confirming once real WAVs land — if "Flims-Dorf" / "Lugano-Centro" feel awkward in practice, revisit.
- **Geocoder timeout:** 1 s per attempt with one retry feels right but unverified empirically. Adjust after first observation under real network conditions.
