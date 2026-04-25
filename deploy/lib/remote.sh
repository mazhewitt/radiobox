#!/usr/bin/env bash

log() {
  echo "→ $*"
}

die() {
  echo "Error: $*" >&2
  exit 1
}

require_command() {
  local cmd="$1"
  command -v "$cmd" >/dev/null 2>&1 || die "required command not found: $cmd"
}

read_env_value() {
  local file="$1"
  local key="$2"

  awk -F= -v key="$key" '$1 == key { sub(/^[^=]*=/, "", $0); print $0; exit }' "$file"
}

append_env_if_set() {
  local file="$1"
  local key="$2"
  local value="$3"

  if [[ -n "$value" ]]; then
    printf '%s=%s\n' "$key" "$value" >> "$file"
  fi
}

resolve_vm_provider() {
  if [[ -z "${VM_PROVIDER:-}" ]]; then
    if [[ -n "${VM_INSTANCE_NAME:-}" ]]; then
      VM_PROVIDER="multipass"
    else
      VM_PROVIDER="ssh"
    fi
  fi

  case "$VM_PROVIDER" in
    multipass)
      : "${VM_INSTANCE_NAME:?VM_INSTANCE_NAME not set}"
      : "${VM_USER:=ubuntu}"
      require_command multipass
      ;;
    ssh)
      : "${VM_HOST:?VM_HOST not set}"
      : "${VM_USER:?VM_USER not set}"
      ;;
    *)
      die "VM_PROVIDER must be either 'multipass' or 'ssh' (got '$VM_PROVIDER')"
      ;;
  esac
}

remote_target() {
  printf '%s@%s' "$VM_USER" "$VM_HOST"
}

run_remote_ssh() {
  local script="$1"
  ssh "$(remote_target)" "bash -lc $(printf '%q' "$script")"
}

run_remote() {
  local script="$1"
  local guest_home="/home/$VM_USER"

  if [[ "$VM_PROVIDER" == "multipass" ]]; then
    multipass exec "$VM_INSTANCE_NAME" -- sudo -H -u "$VM_USER" env HOME="$guest_home" bash -lc "$script"
  else
    run_remote_ssh "$script"
  fi
}

run_remote_root() {
  local script="$1"

  if [[ "$VM_PROVIDER" == "multipass" ]]; then
    multipass exec "$VM_INSTANCE_NAME" -- sudo bash -lc "$script"
  else
    ssh "$(remote_target)" "sudo bash -lc $(printf '%q' "$script")"
  fi
}

run_remote_with_guest_env() {
  local script="$1"
  run_remote "set -a; if [[ -f '$VM_DEPLOY_PATH/.env' ]]; then source '$VM_DEPLOY_PATH/.env'; fi; set +a; $script"
}

copy_guest_env_file() {
  local source_file="$1"
  local destination_path="$2"
  local owner="$3"
  local staging_dir="/home/$VM_USER/.cache/radiobox-agent"
  local transfer_path="$staging_dir/radiobox-transfer-${RANDOM}-$(basename "$destination_path")"

  run_remote "install -d -m 700 '$staging_dir'"

  if [[ "$VM_PROVIDER" == "multipass" ]]; then
    multipass transfer "$source_file" "$VM_INSTANCE_NAME:$transfer_path"
  else
    scp "$source_file" "$(remote_target):$transfer_path"
  fi

  run_remote_root "destination_dir=\$(dirname '$destination_path') && install -d -m 755 -o '$owner' -g '$owner' \"\$destination_dir\" && install -m 600 -o '$owner' -g '$owner' '$transfer_path' '$destination_path' && rm -f '$transfer_path'"
}