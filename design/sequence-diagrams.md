# Sequence Diagrams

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
    participant V as Voice (Ollama)
    participant R as Resolver
    participant T as Piper (TTS)

    W->>O: POST /listen (WAV)
    O->>V: intent(audio)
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
    participant V as Voice (Ollama)
    participant R as Resolver
    participant T as Piper (TTS)

    W->>O: POST /listen (WAV)
    O->>V: intent(audio)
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
    participant V as Voice (Ollama)
    participant R as Resolver
    participant T as Piper (TTS)

    W->>O: POST /listen (WAV)
    O->>V: intent(audio)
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
            Note over O: rank_path="fallback_deterministic" — use highest deterministic candidate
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