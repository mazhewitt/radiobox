#!/usr/bin/env bash
#
# Back up / restore the age private key that encrypts Radiobox SOPS secrets,
# to/from the Aduki NAS over SSH.
#
# The key (~/.config/sops/age/keys.txt) is the one secret that can decrypt every
# deploy/ansible/inventory/*.sops.yml file. It is NEVER stored on the NAS in the
# clear: backup passphrase-encrypts it with `age -p` first, restore decrypts with
# `age -d`. This mirrors the convention documented in deploy/ansible/SOPS.md.
#
# Transport: the NAS (a Synology) has the SFTP subsystem disabled and no home
# directory for the service account, so we cannot use sftp/scp. Instead we stream
# the encrypted blob over an `ssh ... cat` exec channel to an absolute path on a
# shared folder. Password auth is fed via SSH_ASKPASS (no sshpass/expect needed),
# which keeps stdin/stdout clean for binary data.
#
# Usage:
#   deploy/scripts/sops-key-nas.sh backup     # encrypt local key -> upload to NAS
#   deploy/scripts/sops-key-nas.sh restore     # download from NAS -> decrypt locally
#
# Credentials come from the repo .env:
#   ADUKI_NAS_USERNAME   SSH user on aduki-nas
#   ADUKI_NAS_PASSWORD   SSH password
#
# Optional env overrides:
#   ADUKI_NAS_HOST    (default: aduki-nas)
#   AGE_KEY_FILE      (default: ~/.config/sops/age/keys.txt)
#   NAS_REMOTE_DIR    (default: /volume3/ImportantFiles/radiobox-backups)
#   NAS_BACKUP_NAME   (default: radiobox-sops-age-key.txt.age)
#   RESTORE_OUT       (default: <AGE_KEY_FILE>.restored)

set -euo pipefail

# --- locate repo root + load .env -------------------------------------------
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
ENV_FILE="$REPO_ROOT/.env"

die() { echo "error: $*" >&2; exit 1; }

[[ -f "$ENV_FILE" ]] || die "no .env at $ENV_FILE"

# Pull only the two creds we need, without sourcing the whole .env.
get_env() {
  local val
  val="$(grep -E "^[[:space:]]*${1}=" "$ENV_FILE" | tail -n1 | cut -d= -f2-)"
  val="${val%\"}"; val="${val#\"}"
  val="${val%\'}"; val="${val#\'}"
  printf '%s' "$val"
}

NAS_USER="$(get_env ADUKI_NAS_USERNAME)"
NAS_PASS="$(get_env ADUKI_NAS_PASSWORD)"
[[ -n "$NAS_USER" ]] || die "ADUKI_NAS_USERNAME not set in $ENV_FILE"
[[ -n "$NAS_PASS" ]] || die "ADUKI_NAS_PASSWORD not set in $ENV_FILE"

NAS_HOST="${ADUKI_NAS_HOST:-aduki-nas}"
AGE_KEY_FILE="${AGE_KEY_FILE:-$HOME/.config/sops/age/keys.txt}"
REMOTE_DIR="${NAS_REMOTE_DIR:-/volume3/ImportantFiles/radiobox-backups}"
BACKUP_NAME="${NAS_BACKUP_NAME:-radiobox-sops-age-key.txt.age}"
REMOTE_PATH="$REMOTE_DIR/$BACKUP_NAME"

command -v age >/dev/null || die "age not found (brew install age)"
command -v ssh >/dev/null || die "ssh not found"

# --- ssh with password auth via SSH_ASKPASS ---------------------------------
# Write a throwaway askpass helper that echoes the NAS password. SSH_ASKPASS_REQUIRE
# =force makes ssh use it regardless of tty, leaving stdin/stdout free for binary.
ASKPASS="$(mktemp -t rb-nas-askpass.XXXXXX)"
printf '#!/bin/sh\nprintf "%%s\\n" "$RB_NAS_PASS"\n' >"$ASKPASS"
chmod 700 "$ASKPASS"
cleanup() { rm -f "$ASKPASS" "${TMP_FILES[@]:-}"; }
TMP_FILES=()
trap cleanup EXIT

ssh_nas() {
  RB_NAS_PASS="$NAS_PASS" SSH_ASKPASS="$ASKPASS" SSH_ASKPASS_REQUIRE=force DISPLAY="${DISPLAY:-:0}" \
  ssh -o StrictHostKeyChecking=accept-new \
      -o PubkeyAuthentication=no \
      -o PreferredAuthentications=password,keyboard-interactive \
      -o NumberOfPasswordPrompts=1 \
      "$NAS_USER@$NAS_HOST" "$@"
}

# shell-quote a path for safe interpolation into a remote command
rq() { printf "%s" "'${1//\'/\'\\\'\'}'"; }

cmd_backup() {
  [[ -f "$AGE_KEY_FILE" ]] || die "age key not found at $AGE_KEY_FILE"

  local enc; enc="$(mktemp -t radiobox-sops-age-key.XXXXXX)"; TMP_FILES+=("$enc")

  echo ">> Encrypting $AGE_KEY_FILE with a passphrase (you will be prompted)..."
  age -p -o "$enc" "$AGE_KEY_FILE"

  echo ">> Uploading to $NAS_USER@$NAS_HOST:$REMOTE_PATH ..."
  ssh_nas "mkdir -p $(rq "$REMOTE_DIR") && cat > $(rq "$REMOTE_PATH")" < "$enc"

  # verify the remote copy matches what we sent
  local local_sum remote_sum
  local_sum="$(shasum -a 256 < "$enc" | cut -d' ' -f1)"
  remote_sum="$(ssh_nas "sha256sum $(rq "$REMOTE_PATH") 2>/dev/null || shasum -a 256 $(rq "$REMOTE_PATH")" | cut -d' ' -f1)"
  [[ "$local_sum" == "$remote_sum" ]] || die "upload verification failed (local $local_sum != remote $remote_sum)"

  echo ">> Done. Encrypted key backed up to $NAS_HOST:$REMOTE_PATH (sha256 verified)."
  echo "   Keep the age passphrase in your password manager."
}

cmd_restore() {
  local out="${RESTORE_OUT:-$AGE_KEY_FILE.restored}"
  local enc; enc="$(mktemp -t radiobox-sops-age-key.XXXXXX)"; TMP_FILES+=("$enc")

  echo ">> Downloading $NAS_USER@$NAS_HOST:$REMOTE_PATH ..."
  ssh_nas "cat $(rq "$REMOTE_PATH")" > "$enc"
  [[ -s "$enc" ]] || die "download failed or empty: $REMOTE_PATH"

  mkdir -p "$(dirname "$out")"
  echo ">> Decrypting (enter the age passphrase used at backup time)..."
  age -d -o "$out" "$enc"
  chmod 600 "$out"
  echo ">> Restored decrypted key to $out"
  if [[ "$out" != "$AGE_KEY_FILE" ]]; then
    echo "   Review it, then move into place:"
    echo "     mv $(rq "$out") $(rq "$AGE_KEY_FILE")"
  fi
}

case "${1:-}" in
  backup)  cmd_backup ;;
  restore) cmd_restore ;;
  *) die "usage: $(basename "$0") {backup|restore}" ;;
esac
