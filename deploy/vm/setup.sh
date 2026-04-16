#!/usr/bin/env bash
# setup.sh — one-time provisioning for the UTM Debian ARM VM
# Run this ON the VM (ssh in first, then execute).

set -euo pipefail

DEPLOY_PATH="${1:-/home/$(whoami)/vm-service}"

echo "→ Installing Node 20..."
curl -fsSL https://deb.nodesource.com/setup_20.x | sudo -E bash -
sudo apt-get install -y nodejs

echo "→ Installing Playwright system dependencies..."
sudo npx playwright install-deps chromium

echo "→ Installing Xvfb (virtual framebuffer for headed Chromium)..."
sudo apt-get install -y xvfb

echo "→ Creating deploy directory: $DEPLOY_PATH"
mkdir -p "$DEPLOY_PATH"

echo "→ Creating .env from example (edit this before first deploy)..."
if [[ ! -f "$DEPLOY_PATH/.env" ]]; then
  cat > "$DEPLOY_PATH/.env" << 'EOF'
BBC_ID_EMAIL=your@email.com
BBC_ID_PASSWORD=yourpassword
STORAGE_STATE_PATH=bbc-storage-state.json
PORT=3000
HOST=0.0.0.0
CDP_PORT=9222
EOF
  echo "  Created $DEPLOY_PATH/.env — fill in BBC_ID_EMAIL and BBC_ID_PASSWORD"
else
  echo "  .env already exists — leaving it unchanged"
fi

echo "→ Creating systemd service..."
sudo tee /etc/systemd/system/vm-service.service > /dev/null << EOF
[Unit]
Description=Radiobox VM browser-control service
After=network.target

[Service]
Type=simple
User=$(whoami)
WorkingDirectory=$DEPLOY_PATH
ExecStartPre=/bin/bash -c 'nordvpn set lan-discovery enable 2>/dev/null; nordvpn status | grep -q "Connected" || nordvpn connect uk'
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
CURRENT_USER=$(whoami)
sudo tee /etc/sudoers.d/vm-service > /dev/null << SUDOERS
${CURRENT_USER} ALL=(ALL) NOPASSWD: /usr/bin/systemctl restart vm-service, /usr/bin/systemctl stop vm-service, /usr/bin/systemctl start vm-service, /usr/bin/systemctl status vm-service
SUDOERS

echo ""
echo "✓ VM setup complete."
echo "  Next steps:"
echo "  1. Edit $DEPLOY_PATH/.env with your BBC ID credentials"
echo "  2. Run deploy.sh from your laptop to push the service"
echo "  3. Start with: sudo systemctl start vm-service"
