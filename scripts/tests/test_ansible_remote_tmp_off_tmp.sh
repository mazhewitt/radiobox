#!/usr/bin/env bash
# Guard for .scratch/dev-vm-tmp-perms-regress-on-boot/01 unit 1: no deploy
# entry point may default Ansible's REMOTE temp under /tmp (the dev VM's /tmp
# has been seen flipping to 0755 root, making the host UNREACHABLE at
# Gathering Facts). Ansible's own default ~/.ansible/tmp applies; an explicit
# ANSIBLE_REMOTE_TEMP override must still pass through. Cannot prove that a
# real deploy-vm gets past Gathering Facts with /tmp at 0755: human VM drill.
# shellcheck disable=SC2016  # checks are eval-ed strings
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$here/../.."
pass=0; fail=0
ok()  { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad() { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1"; fi; }

# Static: every assignment/default of ANSIBLE_REMOTE_TEMP or remote_tmp in
# shell entry points, the Makefile and ansible.cfg must not point under /tmp.
hits="$(cd "$repo" && grep -rnE '(ANSIBLE_REMOTE_TEMP|remote_tmp)[^A-Za-z_]*[=:-]+[[:space:]]*["'\'']?(/private)?/tmp' \
  Makefile deploy scripts --include='*.sh' --include='Makefile' --include='*.cfg' --include='*.yml' \
  --exclude='test_ansible_remote_tmp_off_tmp.sh' 2>/dev/null)"
check "no entry point defaults remote temp under /tmp${hits:+ ($hits)}" '[ -z "$hits" ]'

# Behavioural: evaluate deploy.sh's ANSIBLE_* export block in a subshell.
block="$(grep -E '^export ANSIBLE_' "$repo/deploy/fusion/deploy.sh")"
eff_unset="$(env -u ANSIBLE_REMOTE_TEMP bash -c "$block"$'\nprintf %s "${ANSIBLE_REMOTE_TEMP:-}"')"
check "unset override leaves remote temp off /tmp (got '${eff_unset}')" \
  '[ -z "$eff_unset" ] || [ "$eff_unset" = "~/.ansible/tmp" ]'
eff_custom="$(ANSIBLE_REMOTE_TEMP=/custom bash -c "$block"$'\nprintf %s "${ANSIBLE_REMOTE_TEMP:-}"')"
check "explicit override survives (got '${eff_custom}')" '[ "$eff_custom" = /custom ]'

printf '%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
