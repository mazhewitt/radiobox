## Context

Every Pi service runs as a Podman Quadlet container under systemd with no file logging — all output goes to `stdout`/`stderr` → journald. The Python wakeword service logs via `logging` to stderr (`satellite/src/wakeword.py:2201`), emitting `wake detected … confidence=%.3f` and structured `wake_confidence` fields; `span.py` emits `radiobox.span/v1` JSON lines to stderr. A prior change (`8c91aa4`) overrode Raspberry Pi OS's `Storage=volatile` with a persistent journald drop-in (`Storage=persistent`, `MaxRetentionSec=1month`, `SystemMaxUse=4G`), so logs now survive reboot for ~30 days — but only on the Pi's SD card, reachable only via `journalctl`.

`aduki-nas` (192.168.1.9) is a Synology with Container Manager (Docker) available. The Pi reaches it over the LAN. Deployment is Ansible-driven: Quadlet `.container.j2` templates under `roles/quadlet_install`, env files via `roles/env_rendering`, images via `roles/image_delivery`, and post-deploy assertions via `roles/verification`.

## Goals / Non-Goals

**Goals:**
- Durable, off-box retention of the Pi's full journal, surviving reboot and SD loss.
- Logs queryable by unit, host, time, and embedded fields (confidence, span fields) — without changing Pi application code.
- An agent-friendly analytics surface: span events queryable as typed columns with plain SQL (no LogQL, no regex).
- Fit the existing Ansible/Quadlet model, with a deploy-time verification that delivery actually works.
- ~90-day central retention, disk-bounded so it cannot exhaust the NAS.

**Non-Goals:**
- No changes to what the Pi services log (field extraction happens at query time).
- No shipping from the VM or Mac Studio in this change (natural follow-up; Alloy config is generic enough to reuse).
- No alerting/paging rules — dashboards and ad-hoc LogQL only for now.
- No TLS/auth on the Loki push path (trusted LAN); revisit if the store is ever exposed beyond the LAN.

## Decisions

**Grafana Alloy on the Pi (not Promtail, not journald-upload).**
Alloy is Grafana's supported successor to Promtail (which is EOL 2026), has a first-class `loki.source.journal` component, runs on ARM, and pushes directly to Loki. Alternatives: *Promtail* — deprecated, no new features; *systemd-journal-upload* → *journal-remote* — keeps native journal format but the receiver is awkward to containerize on Synology and gives no query layer; *Vector* — capable and light, but Alloy is the more conventional pairing with Loki and needs less custom config for the journal source.

**Tail journald, don't change app logging.**
Alloy reads `/var/log/journal` (persistent) + `/run/log/journal` and `/etc/machine-id`, mounted read-only into the container. `loki.source.journal` attaches `__journal__systemd_unit` etc.; a `loki.relabel` keeps `unit` and `host`. Confidence and span fields are extracted at query time with LogQL (`| json` for span lines, `| regexp "confidence=(?P<c>[0-9.]+)"` for wake lines). This keeps the change zero-risk to the audio path.

**Loki + Grafana on the NAS via Container Manager, defined by a compose file in-repo.**
`deploy/nas/loki-grafana/compose.yml` is the source of truth; the operator imports it as a Container Manager "Project" (Synology projects are managed through DSM, not Ansible, so we document the import rather than automate it). Loki uses the single-binary filesystem mode with a bounded retention/compactor config; data lives on a NAS volume. Grafana is provisioned with the Loki datasource and a starter wake-confidence dashboard.

**Pi side mirrors existing units exactly.**
New `radiobox-alloy.container.j2` (`Network=host`, `Pull=never` or upstream pull, `Restart=on-failure` with the same StartLimit storm-guard pattern as the other units), `alloy.env.j2` + `config.alloy` template carrying `loki_endpoint`, and new vars in `group_vars/pi.yml` / `host_vars/radiobox-pi.yml`. A `verification` task asserts Loki `/ready` and that a recent Pi log line is queryable.

**Upstream `grafana/alloy` image, not a custom build.**
No app code to bake in, so pull the upstream multi-arch image rather than adding a build to `image_delivery`. Pin a specific tag for reproducibility.

**Dual sink: Loki for humans, a structured span archive for agents.**
Loki is built for label-indexed log *tailing*, not analytical group-by; LogQL is a store-specific DSL, and the free-text wake lines need regex. The recurring analytical workload (false-wake rate bucketed by confidence band over weeks) is far better served by SQL over typed fields. The `radiobox.span/v1` lines are *already* clean JSON (`span.py:92`) carrying `stage`, `dur_ms`, `ok`, `turn_id`, and an `attrs` object (`attrs.wake_confidence`, etc.). An agent runs `SELECT … FROM '…/spans/date=*/spans.ndjson'` with **DuckDB** (zero service, zero DSL, typed columns; `attrs` reads as a nested struct).

**Where the archive is produced — NAS-side export from Loki, NOT an Alloy file fork.** The original plan was to fork span lines to an NDJSON file *inside the Alloy pipeline*. That is **not buildable**: Alloy's Loki pipeline has no local-file sink — it terminates only at `loki.write` (remote Loki HTTP) or `loki.echo` (stderr debug), and there is no `otelcol.receiver.loki` bridge to reach `otelcol.exporter.file` (verified against the Alloy component reference). But the spans are already shipped into Loki (they are journal lines), so a small scheduled exporter on the NAS (`loki-span-export`, part of the Compose stack) queries Loki's `query_range` API for `radiobox.span/v1` over each window and appends a date-partitioned NDJSON archive on a NAS share, deduping by Loki entry timestamp. This is strictly better on the stated constraint: the **Pi side stays journal→Loki only — no Pi application changes**, and the archive concern lives entirely on the NAS where the data already is. Alternatives weighed: *Alloy file fork* — impossible (no sink); *Loki-only* — every agent analysis pays the LogQL+regex tax and group-by stays clunky; *Pi writes spans to a file + rsync* — reintroduces Pi-side machinery and SD wear, the very thing we are avoiding; *push to a real TSDB/SQL DB* — heavier infra than the workload needs and the data is already file-shaped. Loki stays the human surface (browsing, dashboards, all units); the archive is the agent/analytics surface (span events only). Partition by date so DuckDB can prune, and bound it with the same retention window as Loki.

## Risks / Trade-offs

- **New Quadlet `.container` ⇒ structural deploy change** → per CLAUDE.md this needs `make test-from-scratch-deployment`, not just `make test-all`. Called out in tasks.
- **NAS unreachable / down** → Alloy buffers with bounded WAL and retries; positions persist so no gap on reconnect. Bound the WAL so a long outage can't fill the Pi disk; Alloy failure must not affect audio units (separate container, `on-failure` + storm guard).
- **Loki disk growth on the NAS** → retention + compactor enforce the ~90-day window and `SystemMaxUse`-style caps; documented in compose.
- **Double retention cost** → logs now live both on the Pi (~30d) and the NAS (~90d). Acceptable; the on-Pi journal stays as the fast local fallback. Could later shrink the Pi window once NAS shipping is trusted.
- **No auth on Loki push (LAN trust)** → acceptable on the home LAN; documented as an explicit non-goal to revisit before any off-LAN exposure.
- **Journal read permissions in-container** → Alloy must run with access to the journal files and `systemd-journal` group/machine-id; verify on the Pi (real hardware) since UTM/VM journals differ.

## Migration Plan

1. Land NAS compose + import as a Container Manager project; confirm Loki `/ready` and Grafana datasource.
2. Add Pi Ansible wiring (Quadlet, env, vars, image pull, verification) behind a default-on flag.
3. `make test-from-scratch-deployment` (structural), then deploy to `radiobox-pi`.
4. Verify end-to-end: a fresh Pi log line appears in Grafana; reboot the Pi and confirm pre-reboot lines persist in Loki.

**Rollback:** disable/remove the `radiobox-alloy` unit (flag off + redeploy); the persistent on-Pi journal is unaffected. NAS stack can be stopped independently with no impact on the Pi.

## Open Questions

- Exact Loki retention vs NAS free space — default 90d/disk-cap, confirm against actual NAS capacity at deploy.
- Whether to add VM/Mac Studio shipping now or as the follow-up (leaning follow-up).
