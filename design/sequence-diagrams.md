# Sequence Diagrams

## /listen dispatch: claim → picker → scoped → aggregator fallthrough

The orchestrator's `/listen` handler runs a four-path dispatch through the skills router (`crates/radiobox-orchestrator/src/skills/mod.rs`). Each path emits `route_path` in the activation record: `claimed | picker_routed | aggregator_fallthrough`. The `RADIOBOX_SKILL_PICKER` flag controls whether the picker is consulted between claim-miss and aggregator-fallthrough.

The four LLM-using skills (`weather`, `bbc`, `timer`, `shopping-list`) own scoped `dispatch` impls and are advertised to the picker. Regex-only skills (`playback_control`, `now_playing`, `stop_everything`) claim deterministically and never appear in the picker prompt.

The picker has three mechanisms selected via `RADIOBOX_SKILL_PICKER_KIND` (default `hybrid` post-S3.7): `classifier` runs a TF-IDF + LR model in-process (<1 ms inference); `llm` is the pre-S3.7 Gemma 4 call (~600 ms); `hybrid` runs the classifier first and falls back to the LLM call when classifier confidence is below `RADIOBOX_SKILL_PICKER_CONFIDENCE_THRESHOLD` (default 0.7). Each turn records which mechanism produced the pick in the activation row's `picker_kind` field (`classifier | classifier_fallback_llm | llm`).

ASR is mandatory: WAV → ASR → transcript → router. The audio-multimodal LLM path was removed in `openspec/changes/remove-voice-intent-audio-path/` (now archived under that name). ASR failure surfaces as a Piper error TTS + 5xx by default (`RADIOBOX_ASR_FALLBACK=error`). The test-opt-in `RADIOBOX_ASR_FALLBACK=gemma_text` substitutes a placeholder transcript and routes the aggregator (full prompt + union tool list) as the safety net for regression coverage.

```mermaid
sequenceDiagram
    participant W as Wakeword (satellite)
    participant O as Orchestrator (/listen)
    participant A as radiobox-asr-server<br/>(Mac Studio LaunchDaemon)
    participant SR as SkillRouter
    participant P as Picker<br/>(classifier + LLM fallback)
    participant S as Scoped skill LLM<br/>(Gemma, text-only)
    participant AG as Aggregator LLM<br/>(Gemma, text-only, union prompt+tools)
    participant R as Resolver / handler

    W->>O: POST /listen (WAV, X-Radiobox-Turn)
    Note over O: voice.asr span starts

    alt ASR reachable
        O->>A: gRPC Transcribe(audio_wav, turn_id)
        A-->>O: { transcript, dur_ms, model_id }
        Note over O: voice.asr ok=true (~280 ms warm)
        O->>SR: route(Utterance::text(transcript))

        loop each registered skill in order
            SR->>SR: skill.claim(utt) — cheap regex probe, no I/O
        end

        alt some skill claimed
            Note over SR: route_path=claimed<br/>picker_kind=null
            SR->>R: skill.dispatch(utt, claim)<br/>regex fast path, no LLM call
            R-->>SR: SkillOutcome
        else no claim AND picker enabled
            SR->>P: pick(text only) with {id, description} list
            Note over P: classifier inference (<1 ms)<br/>if confidence < threshold → LLM picker call (~600 ms)
            P-->>SR: skill_id (one token) + mechanism<br/>(classifier | classifier_fallback_llm | llm)
            alt picker chose a real skill id
                Note over SR: route_path=picker_routed<br/>picker_pick=<id><br/>picker_kind=<mechanism>
                SR->>S: skill.dispatch(utt) — scoped prompt + skill's tool_subset only
                S-->>SR: tool_call
                SR->>R: per-tool handler<br/>(play_live_radio / start_timer / weather_query / ...)
                R-->>SR: SkillOutcome
            else picker invalid OR chose llm_fallthrough
                Note over SR: route_path=aggregator_fallthrough<br/>picker_kind=null
                SR->>AG: LlmFallthroughSkill — assembled<br/>system_prompt_fragment ∪ tool_subset of every skill
                AG-->>SR: tool_call
                SR->>R: per-tool handler
                R-->>SR: SkillOutcome
            end
        else no claim AND picker disabled
            Note over SR: route_path=aggregator_fallthrough<br/>picker_kind=null
            SR->>AG: assembled prompt + union tools
            AG-->>SR: tool_call
            SR->>R: per-tool handler
            R-->>SR: SkillOutcome
        end

    else ASR unreachable / timeout
        Note over O: voice.asr ok=false<br/>fallback per RADIOBOX_ASR_FALLBACK
        alt RADIOBOX_ASR_FALLBACK=error (default, production hosts)
            Note over O: speak_error("Sorry, I couldn't hear you...")<br/>via existing Piper path
            O-->>W: 5xx<br/>activation outcome=error, error="asr unavailable"
        else RADIOBOX_ASR_FALLBACK=gemma_text (test opt-in)
            O->>SR: route(Utterance::text("audio transcription unavailable"))
            SR->>AG: assembled prompt + union tools (text placeholder)
            AG-->>SR: tool_call
            SR->>R: per-tool handler
            R-->>SR: SkillOutcome
        end
    end

    SR-->>O: RouteResult { skill_id, outcome, route_path, picker_pick, picker_kind }
    O-->>W: { ok, tool, result }
```

**Aggregator-safety-net invariant** (codified in `openspec/specs/skill-routing/spec.md`): the aggregator's `system_prompt_fragment ∪ tool_subset` MUST cover every picker-advertised skill so picker-failure and `gemma_text`-fallback paths still reach them. Removing a tool from the aggregator requires removing its owning skill from the picker in the same change.

**Picker-scope invariant** (same spec): the picker prompt MUST only list skills with their own scoped `dispatch` impl. Advertising a regex-only skill regressed non-weather accuracy 98.3% → 68.3% in the first matrix attempt (S3.5 retro).

## Wake → capture → satellite-local ack → dispatch

The satellite owns wake-detect and the immediate "I heard you" ack. On wake-detect
it pauses active playback (alsa mode only) and opens a VAD-endpointed capture
window. Only when the VAD reports speech does the satellite play a random
pre-rendered ack from `/opt/radiobox/canned/` (the `[acks]` section of the
manifest) and dispatch the captured WAV to `/listen` in parallel. On no-speech
bail-out neither the ack nor the dispatch fires. There is no wake-detect earcon.

```mermaid
sequenceDiagram
    participant U as User
    participant W as Wakeword (satellite)
    participant Snd as ALSA (plug_C50)
    participant O as Orchestrator (/listen)

    U->>W: "Hey Jarvis, play Radio 4"
    Note over W: OpenWakeWord fires<br/>turn_id = new_turn_id()
    W->>O: POST /listening/start (alsa mode only)
    O-->>W: 200 paused
    Note over W: VAD-endpointed capture<br/>(tail 300 ms / no-speech 1500 ms)

    alt speech detected
        Note over W: pick random ack from [acks]
        par non-blocking ack
            W->>Snd: aplay /opt/radiobox/canned/<ack>.wav
        and dispatch
            W->>O: POST /listen (WAV, X-Radiobox-Turn)
            O-->>W: { ok, result }
        end
    else no speech (VAD bail)
        Note over W: log wake.no_speech;<br/>no ack, no /listen
    end
```

## Play ("play Radio 4") — optimistic confirmation

Play speaks the confirmation *before* calling the resolver. If the resolver fails, a
second error utterance is spoken and both TTS attempts are recorded in `tts_attempts`.

```mermaid
sequenceDiagram
    participant W as Wakeword
    participant O as Orchestrator (/listen)
    participant V as SkillRouter<br/>(claim → picker → scoped → aggregator)
    participant R as Resolver
    participant T as Piper (TTS)

    W->>O: POST /listen (WAV)
    O->>V: route(utt)
    V-->>O: ResolvedPlayable::LiveStation("bbc_radio_fourfm")
    
    Note over O: execute_voice_play (optimistic)
    O->>T: speak("Playing BBC Radio 4")
    T-->>O: confirmation TTS diagnostic
    
    O->>R: POST /play (live_radio, bbc_radio_fourfm)
    alt resolver succeeds
        R-->>O: { state: "playing", title: "BBC Radio 4", tier: "tier2" }
        O-->>W: { ok: true, result: { tts, state, title, source, station_id } }
    else resolver fails (e.g. VPN down)
        R-->>O: error
        O->>T: speak("Sorry, I could not resolve that BBC audio.")
        T-->>O: error TTS diagnostic
        O-->>W: { ok: false, result: { tts, tts_attempts: { confirmation, error } } }
    end
```

## Stop ("Hey Jarvis stop") — post-action, silent on failure

Stop only speaks on success. Post-action errors are returned silently — no TTS is
attempted and `result` is `null`. This avoids confusing utterances like
"Sorry, something went wrong" when the user just asked to stop.

```mermaid
sequenceDiagram
    participant W as Wakeword
    participant O as Orchestrator (/listen)
    participant V as SkillRouter<br/>(claim → picker → scoped → aggregator)
    participant R as Resolver
    participant T as Piper (TTS)

    W->>O: POST /listen (WAV)
    O->>V: route(utt)
    V-->>O: ResolvedPlayable::Playback(Stop)
    
    Note over O: execute_voice_post_action
    O->>R: POST /stop
    
    alt stop succeeds
        R-->>O: { state: "stopped" }
        O->>T: speak("Stopped")
        T-->>O: TTS diagnostic
        O-->>W: { ok: true, result: { action: "stop", tts, state: "stopped" } }
    else stop fails (e.g. resolver unreachable)
        R-->>O: error
        Note over O: error_tts: None — no speech on post-action error
        O-->>W: { ok: false, error: { kind: "resolver_unreachable" }, result: null }
    end
```

## Programme — deferred confirmation

Programme (e.g. "play Desert Island Discs") runs the resolver *first*. Confirmation is
spoken only on success. On failure, only the error message is spoken — no optimistic
"Playing Desert Island Discs" is ever uttered before the resolver confirms success.

```mermaid
sequenceDiagram
    participant W as Wakeword
    participant O as Orchestrator (/listen)
    participant V as SkillRouter<br/>(claim → picker → scoped → aggregator)
    participant R as Resolver
    participant T as Piper (TTS)

    W->>O: POST /listen (WAV)
    O->>V: route(utt)
    V-->>O: ResolvedPlayable::Programme("Desert Island Discs")

    Note over O: execute_voice_play_deferred
    O->>R: POST /play (on_demand, "Desert Island Discs")

    alt resolver succeeds
        R-->>O: { state: "playing", title: "Desert Island Discs" }
        O->>T: speak("Playing Desert Island Discs")
        T-->>O: TTS diagnostic
        O-->>W: { ok: true, result: { tts, state, title } }
    else resolver fails (unknown entity)
        R-->>O: error 404
        O->>T: speak("Sorry, I could not find that BBC audio.")
        T-->>O: error TTS diagnostic
        O-->>W: { ok: false, error: { kind: "unknown_entity" }, result: { tts } }
    end
```

## Add to shopping list — deferred confirmation, post-action

`add_to_shopping_list` ("Hey Jarvis, add spaghetti to the shopping list") wraps
the `verygoodplugins/whatsapp-mcp` Go bridge's `POST /api/send` behind a
purpose-bound MCP tool. Confirmation is deferred: the orchestrator only speaks
"added &lt;item&gt;" *after* the bridge acknowledges the send, so a failed
delivery never produces a misleading success utterance. Failures speak a
kind-specific message ("I couldn't reach WhatsApp" / "WhatsApp didn't accept
that") with no retries — at-most-once delivery is intentional, since a retry
on a "lost response" would post the same item twice.

The bridge runs outside the VPN — WhatsApp Web is geo-neutral and routing it
through gluetun would couple bridge availability to VPN session health. The
group JID is per-host config (`RADIOBOX_SHOPPING_LIST_GROUP_JID`); Pi prod
points at the family chat, Fusion dev points at a separate test group. The Go
bridge has no HTTP `list_chats`, so misconfigured JIDs surface on the first
send (not at startup) — see [openspec/changes/shopping-list-add/design.md](../openspec/changes/shopping-list-add/design.md) D6.

```mermaid
sequenceDiagram
    participant W as Wakeword
    participant O as Orchestrator (/listen)
    participant V as SkillRouter<br/>(claim → picker → scoped → aggregator)
    participant B as WhatsApp bridge<br/>(127.0.0.1:8092)
    participant T as Piper (TTS)
    participant WA as WhatsApp servers

    W->>O: POST /listen (WAV)
    O->>V: route(utt)
    V-->>O: ResolvedPlayable::AddToShoppingList("Spaghetti")

    Note over O: normalize_item:<br/>lowercase, trim, strip courtesy prefixes,<br/>"Could you Spaghetti " → "spaghetti"
    Note over O: execute_add_to_shopping_list<br/>(deferred confirmation)
    O->>B: POST /api/send<br/>{ recipient: $JID, message: "spaghetti" }<br/>(3s timeout)

    alt bridge accepts (success: true)
        B->>WA: whatsmeow Web protocol
        WA-->>B: message id
        B-->>O: { success: true, message: "Message sent to ..." }
        O->>T: speak("added spaghetti")
        T-->>O: TTS diagnostic
        O-->>W: { ok: true, tool: "add_to_shopping_list",<br/>result: { item, group_jid, wa_message_id, tier: "wa_send", tts } }

    else bridge reports send failure (success: false / 4xx)
        B-->>O: { success: false, message: "group not found" }
        O->>T: speak("WhatsApp didn't accept that, please try again.")
        T-->>O: TTS diagnostic
        O-->>W: HTTP 502<br/>{ ok: false, error: { kind: "whatsapp_send_failed" }, result: { tts } }

    else bridge unreachable (timeout / 5xx / connection refused)
        Note over B: container stopped<br/>or whatsmeow disconnected
        O->>T: speak("I couldn't reach WhatsApp, please try again.")
        T-->>O: TTS diagnostic
        O-->>W: HTTP 503<br/>{ ok: false, error: { kind: "whatsapp_unreachable" }, result: { tts } }

    else item normalizes to empty
        Note over O: validation: item < 2 chars after normalize
        O->>T: speak("I didn't catch what to add.")
        T-->>O: TTS diagnostic
        O-->>W: HTTP 400<br/>{ ok: false, error: { kind: "validation" }, result: { tts } }
        Note over B: bridge NOT contacted
    end
```

Direct `POST /mcp/tools/add_to_shopping_list` skips Piper entirely (per the
existing rule that direct MCP tools are JSON-only); the same bridge call runs
but no TTS is invoked.

## Programme — search and rank (RADIOBOX_ON_DEMAND_RANKING=on)

When the ranking flag is enabled, on-demand resolution splits into two resolver calls
with orchestrator-side scoring between them. Ollama is only called when the deterministic
score is ambiguous; low-confidence results return `unknown_entity` rather than playing
the wrong show.

```mermaid
sequenceDiagram
    participant W as Wakeword
    participant O as Orchestrator (root netns)
    participant R as Resolver (bbc netns)
    participant L as Ollama (LAN)
    participant T as Piper (TTS)

    W->>O: POST /listen (WAV)
    O->>O: intent(audio) → Programme("PM")

    O->>R: POST /resolve/candidates { name: "PM" }
    R-->>O: { candidates: [{ programme_id, title, href }, ...] }

    Note over O: ranking::select(candidates, "pm")

    alt DeterministicClear — one candidate clearly wins
        Note over O: rank_path="deterministic_clear"
        O->>R: POST /play/chosen { programme_id, title, href }
        R-->>O: { state: "playing", title: "PM" }
        O->>T: speak("Playing PM")
        T-->>O: TTS diagnostic
        O-->>W: { ok: true, result: { tts, state, title } }

    else LlmNeeded — top candidates are too close to call
        O->>L: POST /v1/chat/completions (rank prompt, JSON mode)
        alt Ollama returns valid index
            L-->>O: { index: 0, reason: "..." }
            Note over O: rank_path="llm_ranked"
            O->>R: POST /play/chosen { programme_id, title, href }
            R-->>O: { state: "playing", title: "PM" }
            O->>T: speak("Playing PM")
            T-->>O: TTS diagnostic
            O-->>W: { ok: true, result: { tts, state, title } }
        else Ollama returns null / malformed
            L-->>O: { index: null }
            Note over O: rank_path="llm_none"
            O->>T: speak("Sorry, I could not find that BBC audio.")
            T-->>O: TTS diagnostic
            O-->>W: { ok: false, error: { kind: "unknown_entity" }, result: { tts } }
        else Ollama unreachable
            Note over O: rank_path="fallback_no_opinion", confirm_trigger="no_opinion" — no opinion was formed; highest deterministic candidate is a guess
            O->>R: POST /play/chosen { programme_id, title, href }
            R-->>O: { state: "playing", title: "PM" }
            O->>T: speak("Playing PM")
            T-->>O: TTS diagnostic
            O-->>W: { ok: true, result: { tts, state, title } }
        end

    else LowConfidence — no candidate above MIN_PLAUSIBLE
        Note over O: rank_path="low_confidence"
        O->>T: speak("Sorry, I could not find that BBC audio.")
        T-->>O: TTS diagnostic
        O-->>W: { ok: false, error: { kind: "unknown_entity" }, result: { tts } }
    end
```

## Spotify skill: claim → fast-path / scoped LLM → search → play

The Spotify skill is registered as a regex-claim skill behind BBC in the skill list. Its claim regex matches `\b(spotify|album|track|artist|playlist)\b` (case-insensitive, word-bounded); BBC's `\bbbc\b` claim wins when both keywords are present.

```mermaid
sequenceDiagram
    participant W as Wakeword (satellite)
    participant O as Orchestrator (/listen)
    participant SR as SkillRouter
    participant SP as SpotifySkill
    participant L as Gemma<br/>(scoped chat, tools=[play_spotify])
    participant SC as SpotifyClient<br/>(in orchestrator)
    participant API as Spotify Web API
    participant LS as librespot<br/>(Connect receiver, separate Quadlet)
    participant T as TTS (piper)

    W->>O: POST /listen (WAV)
    O->>SR: route(utterance "play blur on spotify")
    SR->>SP: claim() — matches \bspotify\b ?
    SP-->>SR: Some(Claim)
    SR->>SP: dispatch()

    alt Fast-path regex hits "play X on spotify"
        Note over SP: extract_query_fast_path → "blur"
    else Fast-path miss
        SP->>L: chat(SPOTIFY_SCOPED_SYSTEM_PROMPT, tools=[play_spotify])
        L-->>SP: tool_call play_spotify { query }
    end

    SP->>SC: search(query, types=artist,album,playlist)
    SC->>API: GET /v1/search?type=artist,album,playlist&q=...
    API-->>SC: { artists, albums, playlists }
    Note over SC: 4-step heuristic:<br/>1. top artist name match → Artist<br/>2. owner.id=="spotify" playlist → Playlist<br/>3. top album → Album<br/>4. top playlist fallback<br/>5. Empty → "couldn't find"

    SC-->>SP: SearchOutcome::Pick { uri, kind, name }
    SP->>SC: lookup_device_by_name("Radiobox")
    SC->>API: GET /v1/me/player/devices
    API-->>SC: { devices }
    SC-->>SP: DeviceInfo { id, is_active }

    opt device not active
        SP->>SC: transfer(device_id)
        SC->>API: PUT /v1/me/player { device_ids }<br/>(Content-Length: 0)
    end

    SP->>SC: play_context(uri, device_id)
    SC->>API: PUT /v1/me/player/play { context_uri }
    API-->>SC: 204
    API-->>LS: stream audio (Connect handoff)
    Note over LS: ALSA out via baked alias<br/>(plug_C50 on Pi, default on the Fusion VM)

    Note over SP: state.current_provider := Spotify
    SP-->>SR: SkillOutcome { tool: "play_spotify", result }
    SR-->>O: RouteResult
    Note over O: activations record routing.current_provider="spotify"
    O-->>W: { ok: true, result: { context_type, context_name, device_name } }
    Note over O: music is the ack — no spoken confirmation
```

For subsequent `playback_control` and `now_playing` turns, the handler reads `state.current_provider`: `Spotify` branches into `SpotifyClient::pause` / `resume` / `currently_playing`; `Bbc` retains the resolver delegation. A successful BBC play flips the provider back to `Bbc`.