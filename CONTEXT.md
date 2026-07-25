# Context — cross-cutting glossary

Terms used across multiple capabilities or at the system level. Capability-internal
meaning lives in `openspec/specs/<capability>/spec.md` (the spec wins there); this
file summarises and links. See `CONTEXT-MAP.md` for where each kind of knowledge lives.

## Satellite — wake loop

### Turn policy

The pure decision logic for a wake-triggered turn, in `satellite/src/turn_policy.py`.
A wake event runs through up to two VAD-endpointed capture windows; after each window
the loop must decide what to do next (dispatch the captured audio, run the
preroll-rescue, open the late-boop second window, or give up). Those decisions —
including the speech-end-tick and deferred-ack suppression rules — are the most
behaviour-critical part of the wake loop. The turn policy isolates them as two pure
functions (`decide_after_first_window`, `decide_after_second_window`) over plain
facts, so the whole decision tree is testable as an input→action table with no audio
device, no orchestrator, and no fixtures. `run_loop` in `detect_loop.py` is the *driver*:
it gathers the facts, calls the policy, and enacts the result. The behavioural
contract these functions encode is the `wake-word-loop` spec.

### TurnAction

The value a turn-policy decision returns. Names *what* the driver should do for a
capture window: the `kind` (dispatch / open second window / give up / nothing), the
`WavSource` to assemble (preroll+capture, preroll-only, capture-only), and the cue
intent (`play_tick`, `schedule_ack`, `cancel_listen`). Carrying the cue intent in the
`TurnAction` is deliberate — it makes the tick/ack suppression rules part of the
tested policy rather than driver lore.

### Capture-and-dispatch

The satellite's reusable step that turns captured audio into a `/listen` POST:
`_execute_dispatch` in `dispatch.py`. It enacts a dispatch `TurnAction` — fires the
configured cues, assembles the WAV named by the action's `WavSource`, and POSTs to the
orchestrator. The first-window path and the after-boop second window both route
through it so the cue/dispatch contract lives in one place; a future
orchestrator-triggered follow-up turn (multi-turn dialogue, where the orchestrator
owns the conversation state and pushes a "listen now" signal) reuses the same step
rather than re-implementing it.

## Observability — off-box log aggregation

### log-aggregation capability

Durable, queryable, off-box retention of the radiobox hosts' system journals. The
capability spec is `openspec/specs/log-aggregation/spec.md`; the NAS stack and its
operator runbook live in `deploy/nas/loki-grafana/`. Distinct from
`latency-observability` (in-process span *timing*) and `device-health` (live health
state): this is about durably keeping and querying the logs those produce, not new
telemetry.

### Pi → NAS log path

Every Pi service is a Podman Quadlet container logging stdout/stderr → journald (made
persistent for ~30d on-box by commit `8c91aa4`). A new **Grafana Alloy** container
(`radiobox-alloy`, gated on `log_shipping_enabled`) tails the whole journal
(`loki.source.journal`) and pushes every unit to **Loki** on `aduki-nas`
(`192.168.1.9:3100`), labelled by `host` + `unit`. Provisioned through the existing
Ansible model (`env_rendering` renders `alloy.env` + `config.alloy`; `quadlet_install`
installs the unit; `image_delivery` pulls the upstream image; `verification` asserts
end-to-end delivery). LAN-only, no auth — see the NAS README. No Pi application code
changes: confidence and `radiobox.span/v1` fields are already in the journal.

### Dual query surfaces (Loki vs span archive)

Two surfaces over the same data:
- **Loki + Grafana** — the *human* surface: browse/tail/dashboard any unit via LogQL
  (e.g. regex-extract `confidence=` from wake lines; `| json` over span lines).
- **Span archive** — the *agent/SQL* surface: a NAS-side exporter
  (`loki-span-export`) pulls `radiobox.span/v1` lines back out of Loki on a schedule
  and writes a date-partitioned NDJSON archive that **DuckDB** reads as typed columns
  (`attrs.wake_confidence`, etc.) — plain SQL group-by, no LogQL/regex. It is exported
  *from Loki on the NAS*, not forked in Alloy, because Alloy's Loki pipeline has no
  local-file sink; this keeps the Pi side journal→Loki only.
