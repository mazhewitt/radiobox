# shellcheck shell=bash
#
# Fixture-mode swap of /etc/radiobox/wakeword.env, shared by the three sites
# that rewrite it (verify.sh ZW6, wakeword-fixture-e2e.sh,
# wakeword-stop-fixture-e2e.sh). .scratch/vm-test-suite-gaps/02: a failed run
# once left the VM's env in fixture mode; whichever exit path leaked, the swap
# now refuses to stack on a leaked env and fails loudly if it cannot restore.
#
# Sourcing defines functions only (no ssh, no side effects). The sites run it
# on the guest by injecting the text into their remote script:
#   $(declare -f with_fixture_wakeword_env _wakeword_fixture_env_restore)
#
# Usage: with_fixture_wakeword_env <site> <command...> < fixture-env-content
#   Snapshots the live env to $WAKE_BAK_DIR/wakeword.env.<site>.bak, writes
#   stdin as the new env, runs <command...> in a subshell whose single EXIT
#   trap restores, reset-faileds and restarts the unit, removes the bak and
#   asserts the restored env is not in fixture mode.
# WAKE_ENV_DIR / WAKE_BAK_DIR override /etc/radiobox and /var/lib/radiobox
# (tests); `systemctl` is called by name so a test can shadow it.

with_fixture_wakeword_env() {
  local site="$1"; shift
  local env_file="${WAKE_ENV_DIR:-/etc/radiobox}/wakeword.env"
  local bak_dir="${WAKE_BAK_DIR:-/var/lib/radiobox}"
  local bak="$bak_dir/wakeword.env.$site.bak"
  if grep -q '^RADIOBOX_WAKE_INPUT=fixture' "$env_file" 2>/dev/null; then
    echo "✗ wakeword.env is in fixture mode (leaked from an earlier run) — run make deploy-vm" >&2
    return 1
  fi
  (
    if [ ! -d "$bak_dir" ]; then
      mkdir -p "$bak_dir" || { echo "✗ cannot create $bak_dir for the wakeword.env snapshot" >&2; exit 1; }
    fi
    cp "$env_file" "$bak" || { echo "✗ cannot snapshot wakeword.env to $bak" >&2; exit 1; }
    trap '_wakeword_fixture_env_restore "$env_file" "$bak"' EXIT
    cat > "$env_file"
    "$@" </dev/null
  )
}

_wakeword_fixture_env_restore() {
  local rc=$? env_file="$1" bak="$2" ok=1
  if cp "$bak" "$env_file"; then
    rm -f "$bak"
  else
    echo "✗ cannot restore wakeword.env from $bak — the env may be left in fixture mode" >&2
    ok=0
  fi
  systemctl reset-failed radiobox-wakeword.service >/dev/null 2>&1 || :
  if ! systemctl restart radiobox-wakeword.service >/dev/null 2>&1; then
    echo "⚠ radiobox-wakeword.service failed to restart after wakeword.env restore" >&2
  fi
  if grep -q '^RADIOBOX_WAKE_INPUT=fixture' "$env_file" 2>/dev/null; then
    echo "✗ wakeword.env is still in fixture mode after restore" >&2
    ok=0
  fi
  if [ "$ok" = 1 ]; then exit "$rc"; fi
  exit 1
}
