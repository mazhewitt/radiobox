#!/usr/bin/env bash
# setup.sh — one-time provisioning for the Linux VM
# Tested on Ubuntu 24.04 Multipass and Debian arm64 reference hosts.
# Run this ON the VM (ssh or multipass exec in first, then execute).

set -euo pipefail

DEPLOY_PATH="${1:-/home/$(whoami)/vm-service}"
CURRENT_USER="$(whoami)"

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

echo "→ Installing Node 20..."
curl -fsSL https://deb.nodesource.com/setup_20.x | sudo -E bash -
sudo apt-get install -y nodejs

echo "→ Installing system Chromium (required for Tier 3 playback)..."
if package_has_candidate chromium; then
  sudo apt-get install -y chromium
elif package_has_candidate chromium-browser; then
  sudo apt-get install -y chromium-browser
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
sudo apt-get install -y xvfb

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

echo "→ Cleaning up any stale vm-service processes from a previous install..."
pkill -9 node 2>/dev/null || true
pkill -9 chromium 2>/dev/null || true
pkill -9 headless_shell 2>/dev/null || true
sleep 1

echo "→ Creating systemd service..."
sudo tee /etc/systemd/system/vm-service.service > /dev/null << EOF
[Unit]
Description=Radiobox VM browser-control service
After=network.target

[Service]
Type=simple
KillMode=control-group
User=$(whoami)
WorkingDirectory=$DEPLOY_PATH
ExecStartPre=/bin/bash -c 'pkill -9 node 2>/dev/null || true; pkill -9 chromium 2>/dev/null || true; pkill -9 headless_shell 2>/dev/null || true; pkill -9 Xvfb 2>/dev/null || true; sleep 1; rm -f /tmp/.X[0-9]*-lock /tmp/.X11-unix/X[0-9]* 2>/dev/null; true'
ExecStartPre=/bin/bash -lc 'nordvpn set lan-discovery enable 2>/dev/null || true; if nordvpn status 2>&1 | grep -q "Connected"; then exit 0; fi; if nordvpn connect "\${NORDVPN_CONNECT_GROUP:-uk}" >/tmp/radiobox-nordvpn-connect.log 2>&1; then exit 0; fi; if grep -Eqi "login|logged in|authenticate|token" /tmp/radiobox-nordvpn-connect.log; then if [[ -z "\${NORDVPN_ACCESS_TOKEN:-}" ]]; then echo "NordVPN login required; set NORDVPN_ACCESS_TOKEN in $DEPLOY_PATH/.env" >&2; cat /tmp/radiobox-nordvpn-connect.log >&2; exit 1; fi; nordvpn login --token "\${NORDVPN_ACCESS_TOKEN}" >/tmp/radiobox-nordvpn-login.log 2>&1 || { cat /tmp/radiobox-nordvpn-login.log >&2; exit 1; }; nordvpn connect "\${NORDVPN_CONNECT_GROUP:-uk}" >/tmp/radiobox-nordvpn-connect.log 2>&1 || { cat /tmp/radiobox-nordvpn-connect.log >&2; exit 1; }; else cat /tmp/radiobox-nordvpn-connect.log >&2; exit 1; fi'
ExecStart=/usr/bin/xvfb-run --auto-servernum --server-args="-screen 0 1280x720x24" /usr/bin/node index.js
Restart=on-failure
RestartSec=5
EnvironmentFile=$DEPLOY_PATH/.env

[Install]
WantedBy=multi-user.target
EOF

sudo systemctl daemon-reload
sudo systemctl enable vm-service

echo "→ Allowing passwordless systemctl for vm-service..."
sudo tee /etc/sudoers.d/vm-service > /dev/null << SUDOERS
${CURRENT_USER} ALL=(ALL) NOPASSWD: /usr/bin/systemctl restart vm-service, /usr/bin/systemctl stop vm-service, /usr/bin/systemctl start vm-service, /usr/bin/systemctl status vm-service
SUDOERS

echo ""
echo "✓ VM setup complete."
echo "  Next steps:"
echo "  1. Edit $DEPLOY_PATH/.env with your BBC ID credentials"
echo "  2. Run deploy.sh from your laptop to push the service"
echo "  3. Start with: sudo systemctl start vm-service"
