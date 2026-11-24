#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

# shellcheck disable=SC1091
source "$REPO_ROOT/deploy/lib/remote.sh"
source "$REPO_ROOT/deploy/lib/vm_selfheal.sh"
source "$REPO_ROOT/deploy/lib/pipewire_stall.sh"
source "$REPO_ROOT/deploy/lib/capture_mute.sh"
source "$REPO_ROOT/deploy/lib/corpus_replay.sh"

MODE="${1:-all}"
SKIP_VM_E2E="${SKIP_VM_E2E:-0}"
VM_RESOLVER_HOST_PORT="${VM_RESOLVER_HOST_PORT:-13000}"
# Known-open guest port used as the VM-stage positive control (orchestrator).
VM_ORCHESTRATOR_PORT="${VM_ORCHESTRATOR_PORT:-8080}"

VM_RESOLVER_TUNNEL_PID=""

ok() {
  echo "✓ $*"
}

section() {
  printf '\n==> %s\n' "$*"
}

die() {
  echo "Error: $*" >&2
  exit 1
}

is_truthy() {
  case "${1:-}" in
    1|true|TRUE|yes|YES|on|ON)
      return 0
      ;;
    *)
      return 1
      ;;
  esac
}

require_command() {
  local cmd="$1"
  command -v "$cmd" >/dev/null 2>&1 || die "required command not found: $cmd"
}

start_vm_resolver_tunnel() {
  local vm_host="$1"
  local vm_port="$2"
  local vm_user="$3"
  local resolver_url="http://127.0.0.1:$VM_RESOLVER_HOST_PORT"

  require_command ssh
  require_command curl

  ssh -o StrictHostKeyChecking=accept-new \
    -o ExitOnForwardFailure=yes \
    -p "$vm_port" \
    -N \
    -L "127.0.0.1:${VM_RESOLVER_HOST_PORT}:127.0.0.1:3000" \
    "$vm_user@$vm_host" >/dev/null 2>&1 &
  VM_RESOLVER_TUNNEL_PID=$!

  for _ in $(seq 1 20); do
    if curl -fsS --max-time 2 "$resolver_url/health" >/dev/null 2>&1; then
      ok "VM resolver tunnel is serving $resolver_url"
      return 0
    fi
    if ! kill -0 "$VM_RESOLVER_TUNNEL_PID" >/dev/null 2>&1; then
      die "VM resolver tunnel exited before $resolver_url became reachable."
    fi
    sleep 1
  done

  die "Timed out waiting for VM resolver tunnel at $resolver_url."
}

stop_vm_resolver_tunnel() {
  if [[ -n "$VM_RESOLVER_TUNNEL_PID" ]]; then
    kill "$VM_RESOLVER_TUNNEL_PID" >/dev/null 2>&1 || true
    wait "$VM_RESOLVER_TUNNEL_PID" >/dev/null 2>&1 || true
    VM_RESOLVER_TUNNEL_PID=""
  fi
}

on_exit() {
  local rc=$?
  stop_vm_resolver_tunnel
  # Restore the VM capture source if the e2e block exited mid-way with it
  # muted; a failed restore turns the run red (.scratch/vm-test-suite-gaps/04).
  capture_restore_on_exit || { [ "$rc" = 0 ] && rc=1; }
  exit "$rc"
}

trap on_exit EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

run_local() {
  section "Local isolated and mocked tests"
  (
    cd "$REPO_ROOT"
    cargo test
  )
  (
    # tts/ declares its own [workspace], so the root `cargo test` above never
    # compiles it — its tests had never run in the gate
    # (.scratch/archive/vm-piper-speak-hang).
    cd "$REPO_ROOT/tts"
    cargo test
  )
  (
    cd "$REPO_ROOT/resolver"
    npm run build
    npm test
  )
  # Resolver <-> orchestrator contract fixtures: the resolver side ran inside
  # `npm test` above (`test:contract`, which sets CI=1 so a missing snapshot is
  # a failure, never a silent write); the orchestrator-side conformance tests
  # (`--lib contracts`) already ran in the workspace `cargo test` at the top.
  # No separate `cargo test -p radiobox-orchestrator` leg: `-p` resolves
  # features differently from the workspace build, so it recompiled
  # common/voice/orchestrator (~60 s) to re-run the same 8 tests.
  # `make test-contracts` still runs both sides on their own.
  # See .scratch/archive/resolver-contract-fixtures/02-workflow-and-hooks.md.
  (
    cd "$REPO_ROOT"
    python3 -m unittest discover -s deploy/_lib/tests -t .
  )
  (
    # Satellite (wakeword) unit tests. Previously only runnable by hand —
    # every satellite change shipped without this gate seeing it.
    cd "$REPO_ROOT/satellite"
    uv run pytest tests/ -q
  )
  (
    # Nightly turn-audit unit tests (span/log parsing, classifier,
    # metrics, report generation) — fixture-only, no network.
    cd "$REPO_ROOT/tools/turn_audit"
    uv run --extra train pytest tests/ -q
  )
  (
    # Offline latency waterfall (scripts/latency-waterfall.py), incl. the
    # dispatch_path vectors shared with the turn audit.
    cd "$REPO_ROOT"
    python3 -m unittest scripts.tests.test_latency_waterfall
  )
  (
    # Eval results compare script (scripts/eval-compare.py).
    cd "$REPO_ROOT"
    python3 -m unittest scripts.tests.test_eval_compare
  )
  (
    # Spec traceability tool (scripts/spec_trace.py): spec parser, chunks,
    # ledger, tag scan, scan/--gate/baseline, add, promote, validate-rows, apply.
    cd "$REPO_ROOT"
    python3 -m unittest scripts.tests.test_spec_trace scripts.tests.test_spec_trace_cli \
      scripts.tests.test_spec_trace_rows scripts.tests.test_spec_trace_apply
  )
  (
    # Spec-traceability gate: every OpenSpec scenario is either linked to the
    # test that proves it (traceability/ledger.tsv + a `spec:` tag above the
    # test) or listed as unproven in traceability/baseline.txt. Goes red when a
    # new scenario is neither, when a linked scenario's text has changed since
    # the link was made (the spec drifted from its test), or when a tag and the
    # ledger disagree. The gate prints a `fix:` line per category saying what to
    # run. Turned on by Maz, 2026-11-22 (.scratch/spec-traceability/SUMMARY.md).
    cd "$REPO_ROOT"
    python3 scripts/spec_trace.py scan --gate > /dev/null
  )
  (
    # Web-query provider eval harness (scripts/web-query-eval.py), offline:
    # request shapes, response parsing, the blind sheet and the report maths.
    cd "$REPO_ROOT"
    python3 -m unittest scripts.tests.test_web_query_eval
  )
  (
    # The Hue re-key runbook (docs/runbooks/hue-rekey.md) documents the
    # re-pair, SOPS-update and redeploy recovery steps as concrete commands.
    cd "$REPO_ROOT"
    python3 -m unittest scripts.tests.test_pi_deployment_hue_rekey_runbook
  )
  (
    # scripts/bake-canned.sh run end to end with podman stubbed: the [cues]
    # section is skipped (no Piper call, committed cue WAVs kept, skip logged).
    cd "$REPO_ROOT"
    python3 -m unittest scripts.tests.test_wake_word_loop_bake_canned_skips_cues
  )
  (
    # The vm-service-packaging stub spec sends readers to resolver-packaging.
    cd "$REPO_ROOT"
    python3 -m unittest scripts.tests.test_vm_service_packaging_superseded_redirect
  )
  (
    # NAS span archive: the exporter tick is run for real (curl stubbed), the
    # archive is queried with plain SQL and the alert rules are evaluated over
    # it. Needs duckdb + pyyaml, which the repo python lacks, hence uv.
    cd "$REPO_ROOT"
    uv run --no-project --with duckdb --with pyyaml --with pytest \
      pytest scripts/tests/test_log_aggregation_archive_health_and_bands.py -q
  )
  (
    # deploy/satellite/health-check.sh: classification, aggregation and the
    # whole-script runtime contract (remote shell stubbed). These pytest files
    # were in no gate leg until 2026-11-23.
    cd "$REPO_ROOT"
    uv run --no-project --with pytest pytest deploy/satellite/tests -q
  )
  (
    # The AirPlay sidecar (living-room zone): session lifecycle, eISCP amp
    # control, FIFO reader, packaging manifest. These pytest files were in no
    # gate leg until 2026-11-23.
    cd "$REPO_ROOT/airplay"
    uv run pytest tests/ -q
  )
  (
    # Hardware-free proof of the xvf_flash.sh Safe-Mode flash gate
    # (openspec xvf3800-48khz-audio-profile, task 5.5).
    cd "$REPO_ROOT"
    bash deploy/scripts/tests/test_xvf_flash.sh
  )
  (
    # Hardware-free proof of record_voice_session.sh: wakeword restarted on
    # success / failure / interrupt, PipeWire-client capture only
    # (.scratch/family-voice-recognition-gap/01, Plan A item 1).
    cd "$REPO_ROOT"
    bash deploy/scripts/tests/test_record_voice_session.sh
  )
  (
    # 800-line crossing tripwire: fails when a diff pushes a production source
    # file from under 800 lines to over 800, or grows a grandfathered file more
    # than +100 lines past its baseline anchor
    # (.scratch/archive/oversized-source-files/01, Decisions 2 and 3). Deliberately
    # LAST, after the functional layers: a developer mid-TDD on a crossed file
    # still gets their test results before the size complaint.
    cd "$REPO_ROOT"
    bash scripts/check-source-file-size.sh
    bash scripts/tests/test_check_source_file_size.sh
  )
  (
    # Session-artifact tripwire: fails when any TRACKED path looks like a
    # browser profile or captured session state — cookie jars, saved-login
    # databases, bbc-storage-state*.json (openspec change
    # remove-committed-bbc-profile, Decision 3; resolver-packaging spec).
    # A live Chromium profile with BBC ID cookies sat tracked in git for four
    # months before anyone looked; this is the "anyone looks" part.
    cd "$REPO_ROOT"
    bash scripts/check_no_session_artifacts.sh
    bash scripts/tests/test_check_no_session_artifacts.sh
    bash scripts/tests/test_session_artifacts_guard_clean_tree_fast.sh
  )
  (
    # NAS span exporter: its one Loki curl must be time-bounded. Without it a
    # stalled response hung the export loop for 18 days (2026-09-13 → 10-01)
    # with the container "Up" and the archive silently frozen.
    cd "$REPO_ROOT"
    bash scripts/tests/test_export_spans_curl_timeout.sh
    # ...and it heartbeats into Loki + touches a healthchecked liveness file
    # every tick (.scratch/nas-archive-freshness-alert/01).
    bash scripts/tests/test_export_spans_heartbeat.sh
    # Shared wakeword.env fixture swap: restore/refuse/assert on every exit
    # path (.scratch/vm-test-suite-gaps/02).
    bash scripts/tests/test_wakeword_fixture_env_swap.sh
    # ...and the VM stage heals a leaked fixture env on the dev VM only.
    bash scripts/tests/test_vm_selfheal_fixture_env.sh
    # ...and resets a non-1777 guest /tmp on the dev VM only, loud + logged
    # (.scratch/dev-vm-tmp-perms-regress-on-boot/01 unit 2).
    bash scripts/tests/test_vm_selfheal_tmp_mode.sh
    # ...and the fixture upload helper never resets an existing directory's
    # mode: it was what turned the guest /tmp into 0755 (same issue, root cause).
    bash scripts/tests/test_remote_copy_keeps_dir_mode.sh
    # Silent pw-play pre-probe names a PipeWire engine stall, captures
    # diagnostics first, skips Z7/ZW6 (.scratch/vm-test-suite-gaps/03 unit 1).
    bash scripts/tests/test_pipewire_stall_probe.sh
    # ...and the VM stage heals a stalled engine on the dev VM only: restart,
    # re-probe, HEALED + heal log; Pi = named red, no restart (03 unit 2).
    bash scripts/tests/test_vm_selfheal_pipewire_stall.sh
    # VM capture source muted for the e2e block, restored + asserted on every
    # exit path (.scratch/vm-test-suite-gaps/04 unit 1).
    bash scripts/tests/test_capture_mute.sh
    # A live-wake supersede is named as an environment failure before any
    # leg's own expectation message (.scratch/vm-test-suite-gaps/04 unit 2).
    bash scripts/tests/test_e2e_supersede_cause.sh
    # Ansible remote temp off the guest /tmp (.scratch/dev-vm-tmp-perms-regress-on-boot/01).
    bash scripts/tests/test_ansible_remote_tmp_off_tmp.sh
    # Corpus-replay leg gating: Studio-only, =1 force, =0 skip, loud SKIP
    # elsewhere (.scratch/corpus-replay-per-quant-ci-gating unit 1).
    bash scripts/tests/test_corpus_replay_gate.sh
    # The harness itself: local stage before any VM contact, clear VM
    # precondition failures, e2e failures fail the run, live resolver opt-in,
    # podcast fixture skip (test-harness spec).
    bash scripts/tests/test_test_harness_stage_order_and_vm_stage.sh
    # VM never lifecycle-managed, podcast fixture gates the VM stage,
    # the clean-deployment make target chains deploy then this suite
    # (test-harness spec).
    bash scripts/tests/test_test_harness_vm_lifecycle_podcast_and_from_scratch.sh
    # The runbook's contents, local -> corpus replay -> VM order with
    # fail-fast, the SKIP_VM_E2E=1 partial run, and no Pi contact
    # (test-harness spec).
    bash scripts/tests/test_test_harness_runbook_order_partial_and_pi.sh
  )
  (
    # Single-Quadlet-source tripwire: fails when any TRACKED *.container,
    # *.volume or *.network file (with or without .j2) lives outside
    # deploy/ansible/roles/quadlet_install/templates/ (openspec change
    # remove-stale-satellite-quadlets, Decision 4; container-self-healing
    # spec). Six stale copies under deploy/satellite/quadlets/ each claimed
    # to be the source of truth for three slices while nothing read them.
    cd "$REPO_ROOT"
    bash scripts/check_single_quadlet_source.sh
    bash scripts/tests/test_check_single_quadlet_source.sh
    # Vendored WhatsApp bridge drift: the SHA in deploy/whatsapp/upstream.yml
    # must be the one PROVENANCE.md says was vendored, and the Radiobox patch
    # must still apply to the vendored tree (.scratch/whatsapp-bridge-
    # stability/05). Catches a value bump without a re-vendor, or a re-vendor
    # without a patch re-check, here instead of at image-build time.
    bash scripts/check_whatsapp_vendor.sh
    bash scripts/tests/test_check_whatsapp_vendor.sh
  )
  ok "local isolated and mocked tests passed"
}

# Live aggregator corpus replay against the prod Studio Ollama. Local phase
# of `test-all` only (never `test-local`): red on ROUTING DRIFT or on
# ENVIRONMENT CHANGED (Ollama version / model digest differs from the
# fixture's meta stamp); loud SKIP off the Studio or with Ollama down.
run_corpus_replay_leg() {
  section "Corpus replay (aggregator routing vs stamped baseline)"
  (
    cd "$REPO_ROOT"
    run_corpus_replay
  ) || die "corpus replay failed (re-capture with RADIOBOX_CAPTURE_CORPUS_BASELINE=1 only if the drift is acceptable)"
}

run_vm() {
  local vm_host
  local vm_port
  local vm_user
  local vm_provider

  if is_truthy "$SKIP_VM_E2E"; then
    echo "PARTIAL RUN: skipping VM full audio/wake-word e2e because SKIP_VM_E2E=1."
    echo "PARTIAL RUN: this run validated local stages only and did not test full audio or wake-word end-to-end behaviour."
    return 0
  fi

  vm_provider="${VM_PROVIDER:-ssh}"
  vm_host="${VM_HOST:-}"
  vm_port="${VM_PORT:-22}"
  vm_user="${VM_USER:-}"

  [[ -n "$vm_host" ]] || die "VM stage requires VM_HOST to point at the developer-managed SSH target."
  [[ -n "$vm_user" ]] || die "VM stage requires VM_USER to identify the guest login user."

  section "Developer-managed VM full e2e stage"

  # Preflight before any probe. Several probes assert that a port is NOT
  # exposed on the guest LAN address; a stale VM_HOST (the lease moved) makes
  # those assertions true for free while the positive probes fail and point at
  # perfectly healthy services
  # (.scratch/vm-test-suite-gaps/01-env-failures-misreport.md).
  require_guest_answers "$vm_host" "$VM_ORCHESTRATOR_PORT" \
    || die "VM stage preflight failed: the guest did not answer on ${vm_host}:${VM_ORCHESTRATOR_PORT}. Start the VM, or refresh its address in /etc/hosts and ssh_config."
  ok "VM preflight: ${vm_host} resolves and answers on :${VM_ORCHESTRATOR_PORT}"

  # VM-only self-heal of a guest /tmp that is not 1777 (it has flipped to
  # 0755 root and broken later steps): chmod 1777, HEALED, log to
  # /var/lib/radiobox/tmp-mode-heals.log, then any auditd hit
  # (.scratch/dev-vm-tmp-perms-regress-on-boot/01 unit 2).
  VM_PROVIDER="$vm_provider" VM_HOST="$vm_host" VM_PORT="$vm_port" VM_USER="$vm_user" \
    heal_vm_tmp_mode radiobox-vm \
    || die "VM stage: guest /tmp is not 1777 and the self-heal did not fix it"

  # VM-only self-heal of a wakeword.env leaked in fixture mode by an earlier
  # run: re-render via render-env.yml, restart, re-check, log to
  # /var/lib/radiobox/fixture-env-heals.log; red with the named cause if the
  # re-render does not clear it (.scratch/vm-test-suite-gaps/02 unit 2).
  VM_PROVIDER="$vm_provider" VM_HOST="$vm_host" VM_PORT="$vm_port" VM_USER="$vm_user" \
    heal_fixture_wakeword_env radiobox-vm \
    || die "VM stage: wakeword.env in fixture mode and the self-heal did not clear it"

  # VM-only self-heal of a wedged PipeWire engine (healthcheck green, but
  # pw-play hangs; it would red Z7/ZW6 as code): the silent pw-play probe from
  # deploy/lib/pipewire_stall.sh, diagnostics first, then restart pipewire,
  # piper, resolver, wakeword, re-probe, HEALED + log to
  # /var/lib/radiobox/pipewire-stall-heals.log. Before verify.yml and before
  # the capture mute (a pipewire restart recreates kitchen_mic)
  # (.scratch/vm-test-suite-gaps/03 unit 2).
  VM_PROVIDER="$vm_provider" VM_HOST="$vm_host" VM_PORT="$vm_port" VM_USER="$vm_user" \
    heal_pipewire_engine_stall radiobox-vm \
    || die "VM stage: PipeWire engine stall (environment, not code) and the self-heal did not clear it"

  # The VM gate keeps the invasive probes (J/K/L gluetun restart, ZW6 fixture
  # wake round-trip, S9/S11/ZW4/Z7 playback and speech, XVF2/XVF3 triggers):
  # restarts are free on the dev VM and this is the only automated place that
  # proves recovery. A bare `make verify-vm`/`verify-pi` stays read-only
  # (.scratch/archive/verify-pi-invasive-probes/01). It runs the verify playbook
  # (= make verify-vm-full), not verify.sh directly: the state checks live in
  # roles/verification/tasks/main.yml, which then calls verify.sh with
  # RADIOBOX_VERIFY_INVASIVE derived from `verify_invasive`
  # (.scratch/archive/architecture-debt-survey/11-deploy-duplication.md, 11-C).
  (cd "$REPO_ROOT/deploy/ansible" && ansible-playbook verify.yml -e target=laptop_vms -e verify_invasive=true --limit radiobox-vm)
  # Mute the VM capture source for the e2e legs: they post their own WAVs to
  # /listen, and a live wake from the room would supersede the turn under
  # test. Armed after verify.yml (whose capture-muted probe would otherwise
  # trip on our own mute); on_exit restores it on any exit path
  # (.scratch/vm-test-suite-gaps/04 unit 1).
  # Globals, not a call prefix: on_exit reaches the guest after run_vm returns.
  VM_PROVIDER="$vm_provider" VM_HOST="$vm_host" VM_PORT="$vm_port" VM_USER="$vm_user"
  capture_mute || die "VM stage: could not mute the VM capture source for the e2e block"
  VM_PROVIDER="$vm_provider" VM_HOST="$vm_host" VM_PORT="$vm_port" VM_USER="$vm_user" bash "$REPO_ROOT/deploy/satellite/tests/wakeword-fixture-e2e.sh"
  VM_PROVIDER="$vm_provider" VM_HOST="$vm_host" VM_PORT="$vm_port" VM_USER="$vm_user" bash "$REPO_ROOT/deploy/satellite/tests/wakeword-stop-fixture-e2e.sh"
  VM_PROVIDER="$vm_provider" VM_HOST="$vm_host" VM_PORT="$vm_port" VM_USER="$vm_user" bash "$REPO_ROOT/deploy/satellite/tests/play-stop-fixture-e2e.sh"
  VM_PROVIDER="$vm_provider" VM_HOST="$vm_host" VM_PORT="$vm_port" VM_USER="$vm_user" bash "$REPO_ROOT/deploy/satellite/tests/play-stop-live-radio-fixture-e2e.sh"
  VM_PROVIDER="$vm_provider" VM_HOST="$vm_host" VM_PORT="$vm_port" VM_USER="$vm_user" bash "$REPO_ROOT/deploy/satellite/tests/play-stop-podcast-fixture-e2e.sh"
  # playback-intent-state-machine regression: false-wake bail releases
  # the duck within 2 s (cancel POST shortcut) and stop survives across
  # follow-up listen cycles (no `should_unpause_after` resurrection).
  VM_PROVIDER="$vm_provider" VM_HOST="$vm_host" VM_PORT="$vm_port" VM_USER="$vm_user" bash "$REPO_ROOT/deploy/satellite/tests/wake-false-wake-resume-e2e.sh"
  VM_PROVIDER="$vm_provider" VM_HOST="$vm_host" VM_PORT="$vm_port" VM_USER="$vm_user" bash "$REPO_ROOT/deploy/satellite/tests/wake-stop-then-weather-e2e.sh"

  # continued-conversation no-rewake follow-up window (Group 11.2/11.3): real
  # Gemma decider classifying real-ASR replies end-to-end through the
  # orchestrator's follow-up resolver (classes 3/1/4 + one-hop).
  VM_PROVIDER="$vm_provider" VM_HOST="$vm_host" VM_PORT="$vm_port" VM_USER="$vm_user" bash "$REPO_ROOT/deploy/satellite/tests/follow-up-clarify-e2e.sh"
  # bbc-episode-navigation legs (b)/(c): heard latest → yes/no offer window.
  VM_PROVIDER="$vm_provider" VM_HOST="$vm_host" VM_PORT="$vm_port" VM_USER="$vm_user" bash "$REPO_ROOT/deploy/satellite/tests/episode-offer-e2e.sh"
  # bbc-episode-stepping legs (a)/(b)/(c): previous/one-before stepping and
  # the "that's the newest one" ask.
  VM_PROVIDER="$vm_provider" VM_HOST="$vm_host" VM_PORT="$vm_port" VM_USER="$vm_user" bash "$REPO_ROOT/deploy/satellite/tests/episode-stepping-e2e.sh"
  # Topic phrase + spoken list (bbc-episode-topic-and-list): confident topic
  # auto-play, ambiguous topic ask + "the second one", spoken list + "the first one".
  VM_PROVIDER="$vm_provider" VM_HOST="$vm_host" VM_PORT="$vm_port" VM_USER="$vm_user" bash "$REPO_ROOT/deploy/satellite/tests/episode-topic-e2e.sh"
  capture_unmute
  capture_assert_unmuted || die "VM capture left muted after the e2e block"

  section "Resolver Tier 1 RSS live integration against VM resolver"
  start_vm_resolver_tunnel "$vm_host" "$vm_port" "$vm_user"
  (
    cd "$REPO_ROOT/resolver"
    RESOLVER_URL="http://127.0.0.1:$VM_RESOLVER_HOST_PORT" \
      RADIOBOX_LIVE_INTEGRATION=1 \
      npx vitest run tests/integration/podcast.integration.test.ts --no-file-parallelism
  )

  ok "VM full audio/wake-word e2e stage passed"
}

case "$MODE" in
  all)
    run_local
    run_corpus_replay_leg
    run_vm
    ;;
  local)
    run_local
    ;;
  vm)
    run_vm
    ;;
  *)
    die "Usage: $0 [all|local|vm]"
    ;;
esac
