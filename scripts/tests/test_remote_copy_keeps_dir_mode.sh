#!/usr/bin/env bash
# Guard for .scratch/dev-vm-tmp-perms-regress-on-boot/01 (root cause, found
# 2026-11-14): copy_guest_env_file ran `install -d -m 755 -o root -g root`
# on the destination's parent. The e2e fixtures land in /tmp, so every VM
# e2e upload reset the guest /tmp to 0755 root:root and Ansible then reported
# UNREACHABLE. An existing destination directory must be left exactly as it
# is; only a missing one is created (0755, the given owner).
#
# The guest is a temp dir. ssh/scp/sudo are replaced by bash functions and
# `install` by a recording emulation (no root, no temp executables: macOS
# fresh-exec stall). Cannot prove real `install -o root` on Debian: the VM
# stage of `make test-all` leaving /tmp at 1777 is that proof.
# shellcheck disable=SC2016,SC2034,SC2329  # checks are eval-ed strings; stubs called indirectly
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=/dev/null
. "$here/../../deploy/lib/remote.sh"
pass=0; fail=0
ok()  { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad() { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1"; fi; }
mode_of() { python3 -c 'import os,sys; print(oct(os.stat(sys.argv[1]).st_mode & 0o7777)[2:])' "$1"; }

root="$(mktemp -d)"; trap 'rm -rf "$root"' EXIT
VM_PORT=22
guest_home_dir() { echo "$root/home"; }
remote_target() { echo "guest"; }
# scp -P <port> <src> guest:<path>
scp() { cp "$3" "${4#*:}"; }
run_remote() { bash -c "$1"; }
# The root half runs with `install` emulated: -d makes the directory and sets
# its mode (what real install does, also to an EXISTING directory); the file
# form copies. Owner/group are recorded, not applied.
run_remote_root() {
  (
    install() {
      echo "install $*" >> "$root/calls"
      local dir=0 mode="" args=()
      while [ $# -gt 0 ]; do
        case "$1" in
          -d) dir=1; shift;;
          -m) mode="$2"; shift 2;;
          -o|-g) shift 2;;
          *) args+=("$1"); shift;;
        esac
      done
      if [ "$dir" = 1 ]; then
        mkdir -p "${args[0]}" && command chmod "$mode" "${args[0]}"
      else
        cp "${args[0]}" "${args[1]}" && command chmod "$mode" "${args[1]}"
      fi
    }
    eval "$1"
  )
}

src="$root/fixture.wav"; echo "RIFF-fixture" > "$src"

# 1. Existing world-writable sticky directory (the guest /tmp).
tmp="$root/tmp"; mkdir -p "$tmp"; chmod 1777 "$tmp"; : > "$root/calls"
copy_guest_env_file "$src" "$tmp/radiobox-stop.wav" root; rc=$?
check "copy into an existing directory succeeds" '[ "$rc" = 0 ]'
check "existing directory keeps mode 1777 (was reset to 755)" '[ "$(mode_of "$tmp")" = 1777 ]'
check "existing directory is never passed to install -d" '! grep -q "^install -d " "$root/calls"'
check "file is installed with its content" '[ "$(cat "$tmp/radiobox-stop.wav")" = "RIFF-fixture" ]'
check "file is installed 0600 for the given owner" 'grep -q "^install -m 600 -o root -g root " "$root/calls"'
check "transfer file is removed from the staging dir" '[ -z "$(ls -A "$root/home/.cache/radiobox-agent")" ]'

# 2. Missing destination directory is still created, 0755, for the owner.
new="$root/etc/radiobox"; : > "$root/calls"
copy_guest_env_file "$src" "$new/wakeword.env" radiobox; rc=$?
check "copy into a missing directory succeeds" '[ "$rc" = 0 ]'
check "missing directory is created 0755 for the owner" 'grep -q "^install -d -m 755 -o radiobox -g radiobox $new\$" "$root/calls"'
check "created directory has mode 755" '[ "$(mode_of "$new")" = 755 ]'
check "file lands in the created directory" '[ -f "$new/wakeword.env" ]'

printf -- '----\nremote copy dir-mode guard: %d passed, %d failed\n' "$pass" "$fail"
[ "$fail" = 0 ]
