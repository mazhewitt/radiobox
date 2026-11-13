# shellcheck shell=bash
#
# VM-only self-heal for deploy/test-all.sh's VM stage
# (.scratch/vm-test-suite-gaps/02 unit 2). The dev VM may heal a known leaked
# state loudly and count it; the Pi and verify-pi never heal, they fail with
# the named cause. Sourcing defines functions only.
#
# Shared gate: is_dev_vm_host <inventory-host>. VM_PROVIDER is always "ssh",
# so it cannot tell a VM from a Pi; the gate is the Ansible inventory host
# name, matched against RADIOBOX_DEV_VM_HOSTS (space-separated, default
# "radiobox-vm"). Reused by later heals (vm-test-suite-gaps/03 unit 2,
# dev-vm-tmp-perms-regress-on-boot/01 unit 2), which log to
# /var/lib/radiobox/<name>-heals.log via selfheal_record.
#
# The guest-touching steps are defaults, defined only when not already
# defined (a test exports its stubs first):
#   selfheal_run_root <cmd>       (default: bounded ssh + sudo, like run_remote_root)
#   selfheal_rerender_env <host>  (default: ansible-playbook render-env.yml)

is_dev_vm_host() {
  local host="$1" h
  for h in ${RADIOBOX_DEV_VM_HOSTS:-radiobox-vm}; do
    [ "$host" = "$h" ] && return 0
  done
  return 1
}

# Every guest-touching step is bounded: ssh gets ConnectTimeout/BatchMode/
# keepalives, and both defaults run under `timeout` (exit 124 = timed out).
SELFHEAL_SSH_TIMEOUT_S="${SELFHEAL_SSH_TIMEOUT_S:-60}"
SELFHEAL_RERENDER_TIMEOUT_S="${SELFHEAL_RERENDER_TIMEOUT_S:-600}"

# _selfheal_bounded <secs> <cmd...>: run an external command with a hard
# deadline; returns 124 when it is hit. Falls back to unbounded only when no
# timeout binary exists (ssh still carries its own connect/keepalive bounds).
_selfheal_bounded() {
  local secs="$1"; shift
  if command -v timeout >/dev/null 2>&1; then
    timeout "$secs" "$@"
  elif command -v gtimeout >/dev/null 2>&1; then
    gtimeout "$secs" "$@"
  else
    "$@"
  fi
}

declare -F selfheal_run_root >/dev/null || selfheal_run_root() {
  _selfheal_bounded "$SELFHEAL_SSH_TIMEOUT_S" \
    ssh -o ConnectTimeout=10 -o BatchMode=yes -o ServerAliveInterval=5 -o ServerAliveCountMax=3 \
    -p "$VM_PORT" "$(remote_target)" "sudo bash -lc $(printf '%q' "$1")"
}

declare -F selfheal_rerender_env >/dev/null || selfheal_rerender_env() {
  (cd "${REPO_ROOT:?}/deploy/ansible" \
    && _selfheal_bounded "$SELFHEAL_RERENDER_TIMEOUT_S" \
      ansible-playbook render-env.yml -e target=laptop_vms --limit "$1")
}

# selfheal_record <name> <message>: timestamped line in the VM's heal log.
selfheal_record() {
  selfheal_run_root "install -d -m 755 /var/lib/radiobox && printf '%s %s\n' \"\$(date -u +%Y-%m-%dT%H:%M:%SZ)\" '$2' >> /var/lib/radiobox/$1-heals.log"
}

_selfheal_rc_cause() {  # human cause for a non-zero transport/command rc
  case "$1" in
    124) echo "timed out" ;;
    255) echo "ssh failed (rc 255)" ;;
    *)   echo "rc $1" ;;
  esac
}

# _wakeword_env_probe <host>: 0 = fixture mode, 1 = not fixture mode,
# 2 = could not tell (ssh/sudo failure, timeout, missing/unreadable env).
# Only grep's own rc 0/1, echoed back by the guest, counts as an answer.
_wakeword_env_probe() {
  local host="$1" out rc
  out="$(selfheal_run_root "grep -q '^RADIOBOX_WAKE_INPUT=fixture' /etc/radiobox/wakeword.env; echo \"wakeprobe rc=\$?\"")"
  rc=$?
  case "$rc:$out" in
    "0:wakeprobe rc=0") return 0 ;;
    "0:wakeprobe rc=1") return 1 ;;
  esac
  if [ "$rc" = 0 ]; then
    echo "✗ could not read /etc/radiobox/wakeword.env on $host (${out:-no answer})" >&2
  else
    echo "✗ could not read /etc/radiobox/wakeword.env on $host: $(_selfheal_rc_cause "$rc")" >&2
  fi
  return 2
}

# heal_fixture_wakeword_env <inventory-host>: no-op when the env is not in
# fixture mode; on the dev VM re-render + restart + re-check; elsewhere fail.
# Any probe that cannot answer is red, never "not fixture".
heal_fixture_wakeword_env() {
  local host="$1" rc
  _wakeword_env_probe "$host"; rc=$?
  [ "$rc" = 1 ] && return 0
  [ "$rc" = 0 ] || return 1
  if ! is_dev_vm_host "$host"; then
    echo "✗ wakeword.env in fixture mode on $host (leaked from an earlier run) — not a dev VM, no self-heal; redeploy it" >&2
    return 1
  fi
  selfheal_rerender_env "$host"; rc=$?
  if [ "$rc" != 0 ]; then
    echo "✗ wakeword.env in fixture mode on $host: env re-render failed ($(_selfheal_rc_cause "$rc"))" >&2
    return 1
  fi
  selfheal_run_root "systemctl reset-failed radiobox-wakeword.service >/dev/null 2>&1; systemctl restart radiobox-wakeword.service"; rc=$?
  if [ "$rc" != 0 ]; then
    echo "✗ wakeword.env in fixture mode on $host: radiobox-wakeword.service failed to restart after the re-render ($(_selfheal_rc_cause "$rc"))" >&2
    return 1
  fi
  _wakeword_env_probe "$host"; rc=$?  # post-heal re-check
  if [ "$rc" = 0 ]; then
    echo "✗ wakeword.env in fixture mode on $host: still in fixture mode after re-render" >&2
    return 1
  fi
  [ "$rc" = 1 ] || return 1
  echo "⚠ HEALED: wakeword.env was left in fixture mode by an earlier run — re-rendered"
  selfheal_record fixture-env "wakeword.env left in fixture mode; re-rendered on $host" \
    || echo "⚠ could not append to /var/lib/radiobox/fixture-env-heals.log" >&2
  return 0
}

# _tmp_mode_probe <host>: echo "<mode> <owner> <mtime>" of the guest /tmp and
# return 0; return 2 (named cause on stderr) when the guest cannot answer.
_tmp_mode_probe() {
  local host="$1" out rc facts
  out="$(selfheal_run_root "stat -c '%a %U:%G %y' /tmp; echo \"tmpprobe rc=\$?\"")"
  rc=$?
  facts="$(head -n 1 <<<"$out")"
  if [ "$rc" = 0 ] && [ "$(tail -n 1 <<<"$out")" = "tmpprobe rc=0" ] \
    && [[ "$facts" =~ ^[0-7]{3,4}\  ]]; then
    echo "$facts"
    return 0
  fi
  if [ "$rc" = 0 ]; then
    echo "✗ could not stat /tmp on $host (${out:-no answer})" >&2
  else
    echo "✗ could not stat /tmp on $host: $(_selfheal_rc_cause "$rc")" >&2
  fi
  return 2
}

# heal_vm_tmp_mode <inventory-host>: dev VM only (never the Pi: no guest
# command at all elsewhere). /tmp not 1777 -> chmod 1777, re-check, loud
# HEALED, log to /var/lib/radiobox/tmp-mode-heals.log, then the latest auditd
# hit when ausearch exists (.scratch/dev-vm-tmp-perms-regress-on-boot/01 unit 2).
heal_vm_tmp_mode() {
  local host="$1" facts mode owner mtime rc after
  is_dev_vm_host "$host" || return 0
  facts="$(_tmp_mode_probe "$host")" || return 1
  mode="${facts%% *}"
  [ "$mode" = 1777 ] && return 0
  owner="$(cut -d' ' -f2 <<<"$facts")"
  mtime="$(cut -d' ' -f3- <<<"$facts")"
  selfheal_run_root "chmod 1777 /tmp"; rc=$?
  if [ "$rc" != 0 ]; then
    echo "✗ VM /tmp is $mode $owner on $host: chmod 1777 failed ($(_selfheal_rc_cause "$rc"))" >&2
    return 1
  fi
  after="$(_tmp_mode_probe "$host")" || return 1  # post-heal re-check
  if [ "${after%% *}" != 1777 ]; then
    echo "✗ VM /tmp on $host is still ${after%% *} after chmod 1777" >&2
    return 1
  fi
  echo "⚠ HEALED: VM /tmp was $mode $owner (changed $mtime) — reset to 1777"
  selfheal_record tmp-mode "VM /tmp was $mode $owner (changed $mtime) on $host; reset to 1777" \
    || echo "⚠ could not append to /var/lib/radiobox/tmp-mode-heals.log" >&2
  # Best effort, even under a caller's `set -e -o pipefail` (deploy.sh): no
  # ausearch (unit 3 not armed) or a failing one never reds the heal.
  selfheal_run_root "command -v ausearch >/dev/null 2>&1 && ausearch -k tmpmode -i 2>/dev/null | tail -n 20" 2>/dev/null \
    | sed 's/^/  audit: /' || true
  return 0
}

# heal_pipewire_engine_stall <inventory-host> (.scratch/vm-test-suite-gaps/03
# unit 2). Runs the unit-1 silent pw-play probe (deploy/lib/pipewire_stall.sh,
# which the caller sources) over selfheal_run_root. No stall -> no-op. A stall
# (124/137) captures diagnostics FIRST; on the dev VM it then restarts
# pipewire, piper, resolver, wakeword (in that order), re-probes once, prints
# HEALED and logs to /var/lib/radiobox/pipewire-stall-heals.log. Elsewhere it
# only names the stall and restarts nothing. No result / other rc = red.
heal_pipewire_engine_stall() {
  local host="$1" rc diag unit
  # shellcheck disable=SC2034  # read by pipewire_stall.sh
  local PIPEWIRE_RUN_ROOT=selfheal_run_root
  if ! pipewire_silent_play_rc; then
    echo "✗ PipeWire silent pw-play probe on $host got no result (transport failure) — engine state unknown" >&2
    return 1
  fi
  case "$PIPEWIRE_PROBE_RC" in
    0) return 0 ;;
    124|137) ;;
    *) echo "✗ PipeWire silent pw-play probe on $host failed (rc=$PIPEWIRE_PROBE_RC) — check: podman logs radiobox-piper" >&2
       return 1 ;;
  esac
  if pipewire_stall_capture; then diag="$PIPEWIRE_DIAG_PATH"; else diag="capture failed"; fi
  if ! is_dev_vm_host "$host"; then
    echo "✗ PipeWire engine stall (environment, not code) on $host — diagnostics: $diag — not a dev VM, no self-heal" >&2
    return 1
  fi
  for unit in radiobox-pipewire radiobox-piper radiobox-resolver radiobox-wakeword; do
    selfheal_run_root "systemctl restart $unit.service"; rc=$?
    if [ "$rc" != 0 ]; then
      echo "✗ PipeWire engine stall (environment, not code) on $host: $unit.service failed to restart ($(_selfheal_rc_cause "$rc")) — diagnostics: $diag" >&2
      return 1
    fi
  done
  if ! pipewire_silent_play_rc; then  # post-heal re-probe
    echo "✗ PipeWire engine stall (environment, not code) on $host: re-probe after restart got no result — diagnostics: $diag" >&2
    return 1
  fi
  if [ "$PIPEWIRE_PROBE_RC" != 0 ]; then
    echo "✗ PipeWire engine stall (environment, not code) on $host: still stalls after restart (rc=$PIPEWIRE_PROBE_RC) — diagnostics: $diag" >&2
    return 1
  fi
  echo "⚠ HEALED: PipeWire engine stall — restarted (diagnostics: $diag)"
  selfheal_record pipewire-stall "PipeWire engine stall on $host; restarted pipewire piper resolver wakeword (diagnostics: $diag)" \
    || echo "⚠ could not append to /var/lib/radiobox/pipewire-stall-heals.log" >&2
  return 0
}
