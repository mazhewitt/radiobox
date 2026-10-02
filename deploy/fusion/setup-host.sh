#!/usr/bin/env bash
#
# One-shot, idempotent setup of a macOS (Apple Silicon) dev host for the
# Radiobox Fusion dev VM. Assumes VMware Fusion is already installed.
# Every step checks before acting, so re-running on a configured host is a no-op.
#
#   1. Homebrew tooling (ansible, podman, sops, age, qemu, ffmpeg) + Podman machine
#   2. Fusion vmnet8 NAT on 192.168.158.0/24 (the inventory hardcodes
#      192.168.158.1 for host services), a static lease for the guest at
#      192.168.158.129, and an /etc/hosts alias `radiobox-vm`
#   3. Passphrase-free SSH key + ~/.ssh/config entry, so Ansible runs unattended
#   4. Debian 13 arm64 guest built from the cloud image + cloud-init seed
#      (4 vCPU / 4 GiB / 60 GiB / HD-Audio sound), booted and waited on
#   5. Dev ASR: model in ~/.cache/radiobox/models; on a host that also runs the
#      prod ASR LaunchDaemon (Mac Studio, owns :8645) the dev server uses :8646
#      and RADIOBOX_VM_ASR_URL is exported from ~/.zshenv
#   6. Local test deps: npm ci (resolver), radiobox-canned-bake image
#
# The VM uses the host's Ollama on :11434 (no separate dev instance).
# Prompts for sudo only when vmnet config or /etc/hosts needs changing. See deploy/fusion/VM-REQUIREMENTS.md.
#
# Usage: deploy/fusion/setup-host.sh        (or: make setup-dev-host)
#
# Env overrides:
#   VM_NAME     (default: radiobox-vm)
#   VM_USER     (default: $USER)
#   VM_DIR      (default: ~/Virtual Machines.localized/$VM_NAME.vmwarevm)
#   IMAGE_DIR   (default: ~/vm-images)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

VM_NAME="${VM_NAME:-radiobox-vm}"
VM_USER="${VM_USER:-$USER}"
VM_DIR="${VM_DIR:-$HOME/Virtual Machines.localized/$VM_NAME.vmwarevm}"
VMX="$VM_DIR/$VM_NAME.vmx"
IMAGE_DIR="${IMAGE_DIR:-$HOME/vm-images}"

NAT_SUBNET="192.168.158.0"
HOST_IP="192.168.158.1"
VM_IP="192.168.158.129"
VM_MAC="00:50:56:2A:01:29"   # 00:50:56:00-3F range is reserved for static MACs
SSH_KEY="$HOME/.ssh/id_ed25519_radiobox"
DEBIAN_IMAGE_URL="https://cloud.debian.org/images/cloud/trixie/latest/debian-13-generic-arm64.qcow2"

FUSION_APP="/Applications/VMware Fusion.app"
FUSION_LIB="$FUSION_APP/Contents/Library"
VMRUN="$FUSION_APP/Contents/Public/vmrun"
FUSION_PREFS="/Library/Preferences/VMware Fusion"
DHCPD_CONF="$FUSION_PREFS/vmnet8/dhcpd.conf"

PROD_ASR_PLIST="/Library/LaunchDaemons/co.radiobox.asr-server.plist"
PROD_ASR_MODEL="/usr/local/var/radiobox/models/ggml-medium.en.bin"
ASR_MODEL="$HOME/.cache/radiobox/models/ggml-medium.en.bin"
ASR_MODEL_URL="https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-medium.en.bin"

step() { printf '\n==> %s\n' "$*"; }
ok()   { printf '  ok: %s\n' "$*"; }
note() { printf '  %s\n' "$*"; }
die()  { printf 'error: %s\n' "$*" >&2; exit 1; }

# --- preflight ---------------------------------------------------------------
[[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "arm64" ]] || die "needs macOS on Apple Silicon"
[[ -x "$VMRUN" ]] || die "VMware Fusion not found at $FUSION_APP"
command -v brew >/dev/null || die "Homebrew is required (https://brew.sh)"

# --- 1. tooling ----------------------------------------------------------------
step "Homebrew tooling"
for pkg in ansible podman sops age qemu ffmpeg; do
  if brew list --formula "$pkg" >/dev/null 2>&1; then ok "$pkg"; else brew install "$pkg"; fi
done
(cd "$REPO_ROOT/deploy/ansible" && ansible-galaxy collection install -r requirements.yml >/dev/null)
ok "ansible collections"

step "Podman machine"
if ! podman machine inspect >/dev/null 2>&1; then
  podman machine init --cpus 6 --memory 8192 --disk-size 100
fi
if podman info >/dev/null 2>&1; then ok "running"; else podman machine start; fi

# --- 2. Fusion NAT network -------------------------------------------------------
step "Fusion vmnet8 NAT subnet $NAT_SUBNET/24"
restart_vmnet=0
if grep -q "VNET_8_HOSTONLY_SUBNET $NAT_SUBNET" "$FUSION_PREFS/networking" 2>/dev/null \
   && grep -q "subnet $NAT_SUBNET " "$DHCPD_CONF" 2>/dev/null; then
  ok "already on $NAT_SUBNET"
else
  if "$VMRUN" list | grep -q '\.vmx$'; then
    die "stop running Fusion VMs before changing the vmnet8 subnet"
  fi
  sudo "$FUSION_LIB/vmnet-cli" --stop >/dev/null 2>&1 || true
  sudo "$FUSION_LIB/vmnet-cfgcli" vnetcfgadd VNET_8_HOSTONLY_SUBNET "$NAT_SUBNET" >/dev/null
  sudo "$FUSION_LIB/vmnet-cfgcli" vnetcfgadd VNET_8_HOSTONLY_NETMASK 255.255.255.0 >/dev/null
  # Dropping the hash + old dhcpd.conf makes --configure regenerate DHCP/NAT
  # config for the new subnet instead of keeping the old one.
  sudo "$FUSION_LIB/vmnet-cfgcli" vnetcfgremove VNET_8_DHCP_CFG_HASH >/dev/null 2>&1 || true
  [[ -f "$DHCPD_CONF" ]] && sudo mv "$DHCPD_CONF" "$DHCPD_CONF.bak.$(date +%s)"
  sudo "$FUSION_LIB/vmnet-cli" --configure >/dev/null
  restart_vmnet=1
  ok "reconfigured (host is $HOST_IP)"
fi

step "Static DHCP lease $VM_NAME → $VM_IP"
if grep -q "host $VM_NAME " "$DHCPD_CONF"; then
  ok "present"
else
  printf '\nhost %s {\n\thardware ethernet %s;\n\tfixed-address %s;\n}\n' "$VM_NAME" "$VM_MAC" "$VM_IP" \
    | sudo tee -a "$DHCPD_CONF" >/dev/null
  restart_vmnet=1
  ok "added"
fi
if (( restart_vmnet )); then
  sudo "$FUSION_LIB/vmnet-cli" --stop >/dev/null 2>&1 || true
  sudo "$FUSION_LIB/vmnet-cli" --start >/dev/null
  ok "vmnet restarted"
fi

step "/etc/hosts alias"
if grep -qE "^[0-9.]+[[:space:]]+$VM_NAME([[:space:]]|$)" /etc/hosts; then
  ok "present"
else
  echo "$VM_IP $VM_NAME" | sudo tee -a /etc/hosts >/dev/null
  ok "added $VM_IP $VM_NAME"
fi

# --- 3. SSH -----------------------------------------------------------------------
step "SSH key + config"
if [[ -f "$SSH_KEY" ]]; then
  ssh-keygen -y -P '' -f "$SSH_KEY" >/dev/null 2>&1 \
    || die "$SSH_KEY has a passphrase; Ansible needs it passphrase-free"
  ok "$SSH_KEY"
else
  ssh-keygen -t ed25519 -N '' -C "radiobox-dev" -f "$SSH_KEY" >/dev/null
  ok "generated $SSH_KEY"
fi
if grep -qE "^Host .*\b$VM_NAME\b" "$HOME/.ssh/config" 2>/dev/null; then
  ok "ssh config has Host $VM_NAME"
else
  printf '\nHost %s %s\n  HostName %s\n  User %s\n  IdentityFile %s\n  IdentitiesOnly yes\n' \
    "$VM_NAME" "$VM_IP" "$VM_IP" "$VM_USER" "$SSH_KEY" >> "$HOME/.ssh/config"
  ok "added Host $VM_NAME"
fi

# --- 4. Guest VM ----------------------------------------------------------------------
step "Guest VM at $VM_DIR"
if [[ -f "$VMX" ]]; then
  ok "exists"
else
  mkdir -p "$IMAGE_DIR/seed" "$VM_DIR"
  base="$IMAGE_DIR/$(basename "$DEBIAN_IMAGE_URL")"
  [[ -f "$base" ]] || curl -fL -o "$base" "$DEBIAN_IMAGE_URL"

  cat > "$IMAGE_DIR/seed/meta-data" <<EOF
instance-id: $VM_NAME-$(date +%s)
local-hostname: $VM_NAME
EOF
  cat > "$IMAGE_DIR/seed/user-data" <<EOF
#cloud-config
hostname: $VM_NAME
users:
  - name: $VM_USER
    groups: [sudo, audio]
    shell: /bin/bash
    sudo: "ALL=(ALL) NOPASSWD:ALL"
    lock_passwd: true
    ssh_authorized_keys:
      - $(cat "$SSH_KEY.pub")
ssh_pwauth: false
growpart: {mode: auto, devices: ['/']}
package_update: true
packages: [alsa-utils, open-vm-tools, python3, avahi-daemon]
EOF
  # Rock Ridge (-r) matters: without it cloud-init can't find user-data.
  "$FUSION_LIB/mkisofs" -quiet -o "$IMAGE_DIR/seed.iso" -V cidata -J -r \
    "$IMAGE_DIR/seed/user-data" "$IMAGE_DIR/seed/meta-data"

  work="$IMAGE_DIR/work.qcow2"
  cp "$base" "$work"
  qemu-img resize -q "$work" 60G
  qemu-img convert -O vmdk -o subformat=monolithicSparse "$work" "$VM_DIR/$VM_NAME.vmdk"
  rm -f "$work"

  # pcieRootPort bridges are required on arm64 — without them the NIC gets no
  # PCIe slot and vmware-vmx segfaults at power-on. Don't pin pciSlotNumber.
  cat > "$VMX" <<EOF
.encoding = "UTF-8"
config.version = "8"
virtualHW.version = "22"
displayName = "$VM_NAME"
guestOS = "arm-debian12-64"
firmware = "efi"
numvcpus = "4"
memsize = "4096"
nvme0.present = "TRUE"
nvme0:0.present = "TRUE"
nvme0:0.fileName = "$VM_NAME.vmdk"
sata0.present = "TRUE"
sata0:1.present = "TRUE"
sata0:1.deviceType = "cdrom-image"
sata0:1.fileName = "$IMAGE_DIR/seed.iso"
ethernet0.present = "TRUE"
ethernet0.connectionType = "nat"
ethernet0.virtualDev = "e1000e"
ethernet0.addressType = "static"
ethernet0.address = "$VM_MAC"
sound.present = "TRUE"
sound.virtualDev = "hdaudio"
sound.fileName = "-1"
sound.autodetect = "TRUE"
usb.present = "TRUE"
usb_xhci.present = "TRUE"
tools.syncTime = "TRUE"
pciBridge0.present = "TRUE"
pciBridge4.present = "TRUE"
pciBridge4.virtualDev = "pcieRootPort"
pciBridge4.functions = "8"
pciBridge5.present = "TRUE"
pciBridge5.virtualDev = "pcieRootPort"
pciBridge5.functions = "8"
pciBridge6.present = "TRUE"
pciBridge6.virtualDev = "pcieRootPort"
pciBridge6.functions = "8"
pciBridge7.present = "TRUE"
pciBridge7.virtualDev = "pcieRootPort"
pciBridge7.functions = "8"
EOF
  ssh-keygen -R "$VM_NAME" >/dev/null 2>&1 || true
  ssh-keygen -R "$VM_IP" >/dev/null 2>&1 || true
  ok "created"
fi

step "Boot guest"
if "$VMRUN" list | grep -qF "$VMX"; then
  ok "running"
else
  "$VMRUN" -T fusion start "$VMX" nogui >/dev/null
  ok "started"
fi
for _ in $(seq 1 60); do
  if ssh -o ConnectTimeout=4 -o BatchMode=yes -o StrictHostKeyChecking=accept-new "$VM_NAME" true 2>/dev/null; then
    break
  fi
  sleep 5
done
ssh -o BatchMode=yes "$VM_NAME" 'cloud-init status --wait >/dev/null; arecord -l | grep -q "^card"' \
  || die "guest unreachable over SSH, or no capture card (is Sound enabled?)"
ok "SSH up, cloud-init done, sound card present"

# --- 5. ASR -----------------------------------------------------------------------------
step "Dev ASR"
mkdir -p "$(dirname "$ASR_MODEL")"
if [[ -f "$ASR_MODEL" ]]; then
  ok "model present"
elif [[ -f "$PROD_ASR_MODEL" ]]; then
  cp "$PROD_ASR_MODEL" "$ASR_MODEL"; ok "model copied from prod install"
else
  curl -fL -o "$ASR_MODEL" "$ASR_MODEL_URL"; ok "model downloaded"
fi
dev_asr_port=8645
if [[ -f "$PROD_ASR_PLIST" ]]; then
  dev_asr_port=8646
  if grep -q 'RADIOBOX_VM_ASR_URL' "$HOME/.zshenv" 2>/dev/null; then
    ok "RADIOBOX_VM_ASR_URL already in ~/.zshenv"
  else
    printf '\n# Radiobox dev VM: dev ASR on %s (prod ASR LaunchDaemon owns 8645)\nexport RADIOBOX_VM_ASR_URL=http://%s:%s\n' \
      "$dev_asr_port" "$HOST_IP" "$dev_asr_port" >> "$HOME/.zshenv"
    ok "prod ASR present → dev ASR on :$dev_asr_port, exported RADIOBOX_VM_ASR_URL in ~/.zshenv"
  fi
fi

# --- 6. local test deps -------------------------------------------------------------------
step "Local test dependencies"
(cd "$REPO_ROOT/resolver" && npm ci --silent) || die "npm ci (resolver) failed"
ok "npm ci (resolver)"
# episode-topic-e2e synthesises fixtures with the Piper image under this tag.
podman build -q -t radiobox-canned-bake:latest -f "$REPO_ROOT/tts/Containerfile" "$REPO_ROOT/tts" >/dev/null
ok "radiobox-canned-bake image"

# --- next steps ------------------------------------------------------------------------------
asr_cmd="make asr-server-dev"
(( dev_asr_port == 8645 )) || asr_cmd="RADIOBOX_ASR_BIND_ADDR=0.0.0.0:$dev_asr_port make asr-server-dev"
cat <<EOF

Host ready. Remaining manual steps:
EOF
[[ -f "$HOME/.config/sops/age/keys.txt" ]] || cat <<EOF
  - SOPS age key missing: deploy/scripts/sops-key-nas.sh restore
    (needs ADUKI_NAS_USERNAME/ADUKI_NAS_PASSWORD in .env), then move it into place
EOF
cat <<EOF
  - start dev ASR (own terminal):  $asr_cmd
  - open a new shell (picks up ~/.zshenv), then:  make deploy-vm && make test-all
  - first live-mic use: allow VMware Fusion in System Settings → Privacy & Security → Microphone
EOF
