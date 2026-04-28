#!/usr/bin/env bash
# setup.sh — one-time provisioning for the Linux VM
# Tested on Debian arm64 reference hosts (Lima qemu and SSH-managed guests).
# Run this ON the VM (SSH in first, then execute).

set -euo pipefail

DEPLOY_PATH="${1:-/home/$(whoami)/resolver}"
CURRENT_USER="$(whoami)"
VM_TYPE="${VM_TYPE:-}"
REBOOT_REQUIRED_MARKER="/tmp/radiobox-reboot-required"
APT_COMMON_OPTS=(
  -o Acquire::Retries=5
  -o Acquire::http::Timeout=30
  -o Acquire::https::Timeout=30
  -o Dpkg::Use-Pty=0
)

apt_get_safe() {
  sudo env DEBIAN_FRONTEND=noninteractive apt-get "${APT_COMMON_OPTS[@]}" "$@"
}

package_has_candidate() {
  local package="$1"
  local policy

  policy="$(apt-cache policy "$package" 2>/dev/null || true)"
  [[ -n "$policy" ]] || return 1

  grep -q 'Candidate:' <<<"$policy" && ! grep -q 'Candidate: (none)' <<<"$policy"
}

detect_chromium_binary() {
  local candidate

  for candidate in /usr/bin/chromium /snap/bin/chromium /usr/bin/chromium-browser; do
    if [[ -x "$candidate" ]]; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done

  return 1
}

ensure_qemu_audio_kernel_contract() {
  local running_kernel
  local cloud_kernel_packages
  local pkg

  if [[ "$VM_TYPE" != "qemu" ]]; then
    return 0
  fi

  echo "→ Installing qemu guest audio prerequisites (full kernel + ALSA tools)..."
  apt_get_safe install -y linux-image-arm64 alsa-utils

  # /dev/snd/* is root:audio crw-rw----. Without this, mpv --ao=alsa fails with
  # "cannot find card '0'" even though the kernel sees the HDA Intel device.
  sudo usermod -aG audio "$CURRENT_USER"

  if modinfo snd_hda_intel >/dev/null 2>&1; then
    echo "→ qemu guest already has snd_hda_intel available"
    return 0
  fi

  running_kernel="$(uname -r)"
  if [[ "$running_kernel" == *cloud-arm64 ]]; then
    echo "→ Replacing Debian cloud kernel with full arm64 kernel for qemu audio"

    # Remove cloud metapackage and any non-running cloud kernel packages so the
    # next reboot prefers the full arm64 kernel.
    apt_get_safe remove -y linux-image-cloud-arm64 || true

    cloud_kernel_packages="$(dpkg-query -W -f='${Package}\n' 'linux-image-*-cloud-arm64' 2>/dev/null || true)"
    if [[ -n "$cloud_kernel_packages" ]]; then
      while IFS= read -r pkg; do
        [[ -z "$pkg" ]] && continue
        if [[ "$pkg" == "linux-image-${running_kernel}" ]]; then
          echo "→ Leaving running kernel package installed until after reboot: $pkg"
          continue
        fi
        echo "→ Removing non-running cloud kernel package: $pkg"
        apt_get_safe remove -y "$pkg" || true
      done <<< "$cloud_kernel_packages"
    fi

    apt_get_safe autoremove -y || true
    sudo update-grub
    sudo touch "$REBOOT_REQUIRED_MARKER"
    echo "→ Guest reboot required to activate the full arm64 kernel"
    return 0
  fi

  echo "Error: qemu guest still lacks snd_hda_intel after installing linux-image-arm64." >&2
  echo "       Inspect the guest kernel packaging before retrying." >&2
  exit 1
}

ensure_qemu_audio_kernel_contract

echo "→ Installing Node 20..."
curl -fsSL https://deb.nodesource.com/setup_20.x | sudo -E bash -
apt_get_safe install -y nodejs

echo "→ Installing system Chromium (required for Tier 3 playback)..."
if package_has_candidate chromium; then
  apt_get_safe install -y chromium
elif package_has_candidate chromium-browser; then
  apt_get_safe install -y chromium-browser
else
  echo "Error: no supported Chromium package found for this distro." >&2
  echo "       Expected either 'chromium' (Debian) or 'chromium-browser' (Ubuntu snap transitional package)." >&2
  exit 1
fi

CHROMIUM_BINARY="$(detect_chromium_binary || true)"
if [[ -z "$CHROMIUM_BINARY" ]]; then
  echo "Error: Chromium package installed but no executable was found." >&2
  echo "       Expected one of /usr/bin/chromium, /snap/bin/chromium, or /usr/bin/chromium-browser." >&2
  exit 1
fi
echo "→ Using Chromium binary: $CHROMIUM_BINARY"

echo "→ Installing Playwright system dependencies (libraries needed by system Chromium)..."
sudo env HOME="/root" npx --yes playwright install-deps chromium

echo "→ Installing Xvfb (virtual framebuffer for headed Chromium)..."
apt_get_safe install -y xvfb

echo "→ Ensuring NordVPN CLI is installed..."
if ! command -v nordvpn >/dev/null 2>&1; then
  curl -fsSL https://downloads.nordcdn.com/apps/linux/install.sh | sudo sh -s -- -n
fi

echo "→ Verifying NordVPN CLI is available..."
if ! command -v nordvpn >/dev/null 2>&1; then
  echo "Error: NordVPN install completed but the nordvpn CLI is still unavailable." >&2
  exit 1
fi

if getent group nordvpn >/dev/null 2>&1; then
  sudo usermod -aG nordvpn "$CURRENT_USER"
fi

if systemctl list-unit-files nordvpnd.service >/dev/null 2>&1; then
  sudo systemctl enable --now nordvpnd >/dev/null 2>&1 || true
fi

echo "→ Enabling NordVPN LAN discovery for SSH/rsync continuity..."
sudo nordvpn set lan-discovery enable >/dev/null 2>&1 || true
if ! sudo nordvpn settings 2>/dev/null | grep -qi "LAN Discovery: enabled"; then
  echo "Warning: could not verify LAN discovery state from 'nordvpn settings'." >&2
fi

echo "→ Creating deploy directory: $DEPLOY_PATH"
mkdir -p "$DEPLOY_PATH"

echo "→ Creating .env from example (edit this before first deploy)..."
if [[ ! -f "$DEPLOY_PATH/.env" ]]; then
  cat > "$DEPLOY_PATH/.env" << 'EOF'
BBC_ID_EMAIL=your@email.com
BBC_ID_PASSWORD=yourpassword
STORAGE_STATE_PATH=bbc-storage-state.json
CHROMIUM_BINARY=__CHROMIUM_BINARY__
NORDVPN_ACCESS_TOKEN=
NORDVPN_CONNECT_GROUP=uk
PORT=3000
HOST=0.0.0.0
CDP_PORT=9222
EOF
  sed -i.bak "s|__CHROMIUM_BINARY__|$CHROMIUM_BINARY|" "$DEPLOY_PATH/.env"
  rm -f "$DEPLOY_PATH/.env.bak"
  echo "  Created $DEPLOY_PATH/.env — fill in BBC_ID_EMAIL and BBC_ID_PASSWORD"
else
  echo "  .env already exists — leaving it unchanged"
  if ! grep -q '^CHROMIUM_BINARY=' "$DEPLOY_PATH/.env"; then
    printf '\nCHROMIUM_BINARY=%s\n' "$CHROMIUM_BINARY" >> "$DEPLOY_PATH/.env"
    echo "  Added CHROMIUM_BINARY=$CHROMIUM_BINARY"
  fi
fi

echo "→ Cleaning up any stale resolver processes from a previous install..."
pkill -9 node 2>/dev/null || true
pkill -9 chromium 2>/dev/null || true
pkill -9 headless_shell 2>/dev/null || true
sleep 1

echo "→ Creating systemd service..."
sudo tee /etc/systemd/system/resolver.service > /dev/null << EOF
[Unit]
Description=Radiobox VM browser-control service
After=network.target radiobox-bbc-chromium.service
Wants=radiobox-bbc-chromium.service

[Service]
Type=simple
KillMode=control-group
User=$(whoami)
WorkingDirectory=$DEPLOY_PATH
ExecStartPre=+/usr/bin/install -d -m 1777 /tmp /tmp/.X11-unix
ExecStartPre=/bin/bash -c 'pkill -9 node 2>/dev/null || true; pkill -9 chromium 2>/dev/null || true; pkill -9 headless_shell 2>/dev/null || true; pkill -9 Xvfb 2>/dev/null || true; sleep 1; rm -f /tmp/.X[0-9]*-lock /tmp/.X11-unix/X[0-9]* 2>/dev/null; true'
ExecStart=/usr/bin/xvfb-run --auto-servernum --server-args="-screen 0 1280x720x24" /usr/bin/node index.js
Restart=on-failure
RestartSec=5
EnvironmentFile=$DEPLOY_PATH/.env

[Install]
WantedBy=multi-user.target
EOF

sudo systemctl daemon-reload
sudo systemctl enable resolver

echo "→ Allowing passwordless systemctl for resolver..."
sudo tee /etc/sudoers.d/resolver > /dev/null << SUDOERS
${CURRENT_USER} ALL=(ALL) NOPASSWD: /usr/bin/systemctl restart resolver, /usr/bin/systemctl stop resolver, /usr/bin/systemctl start resolver, /usr/bin/systemctl status resolver
SUDOERS

echo ""
echo "✓ VM setup complete."
echo "  Next steps:"
echo "  1. Edit $DEPLOY_PATH/.env with your BBC ID credentials"
echo "  2. Run deploy_vm.py from your laptop to push the service"
echo "  3. Start with: sudo systemctl start resolver"
