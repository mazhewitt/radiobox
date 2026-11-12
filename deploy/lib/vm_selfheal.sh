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
