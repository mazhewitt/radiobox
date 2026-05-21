#!/usr/bin/env bash
# Feedback-loop probe for gluetun tunnel health on the Pi.
# Run from laptop: bash probe.sh
# All commands are ssh-driven; no installs.

set -u

PI=mazhewitt@radiobox-pi
STAMP=$(date -u +%Y-%m-%dT%H:%M:%SZ)
echo "=== probe @ ${STAMP} ==="

ssh "$PI" 'bash -s' <<'REMOTE'
set -u
echo "--- container state ---"
sudo podman ps --filter name=radiobox-gluetun --format "table {{.Names}}\t{{.Status}}\t{{.RunningFor}}\t{{.StartedAt}}"

echo "--- restarts of OpenVPN inside container (since boot) ---"
sudo podman logs radiobox-gluetun 2>&1 | grep -c "restarting VPN" | sed 's/^/count: /'

echo "--- first 3 restart timestamps ---"
sudo podman logs radiobox-gluetun 2>&1 | grep "restarting VPN" | head -3

echo "--- last 5 restart timestamps ---"
sudo podman logs radiobox-gluetun 2>&1 | grep "restarting VPN" | tail -5

echo "--- last 5 healthcheck failure reasons ---"
sudo podman logs radiobox-gluetun 2>&1 | grep "failed to pass the healthcheck" | tail -5

echo "--- control server snapshot ---"
sudo podman exec radiobox-gluetun wget -qO- http://localhost:8000/v1/openvpn/status 2>&1
echo
sudo podman exec radiobox-gluetun wget -qO- http://localhost:8000/v1/publicip/ip 2>&1
echo

echo "--- DNS resolution inside the gluetun netns ---"
sudo podman exec radiobox-gluetun sh -c 'nslookup github.com 2>&1 | head -8' || echo "(nslookup not available)"
sudo podman exec radiobox-gluetun sh -c 'wget -qO- --timeout=5 https://api.ipify.org 2>&1' && echo
sudo podman exec radiobox-gluetun sh -c 'wget -qO- --timeout=5 https://ifconfig.co 2>&1' && echo

echo "--- DNS config inside gluetun ---"
sudo podman exec radiobox-gluetun cat /etc/resolv.conf 2>&1 | head -10

echo "--- routing table ---"
sudo podman exec radiobox-gluetun ip route show 2>&1

echo "--- tun0 ---"
sudo podman exec radiobox-gluetun ip -4 addr show tun0 2>&1 | head -5

echo "--- containers sharing gluetun netns ---"
sudo podman ps --format "table {{.Names}}\t{{.Networks}}" | head -20

echo "--- can bbc-chromium (which lives in gluetun netns) reach BBC? ---"
sudo podman exec radiobox-bbc-chromium sh -c 'wget -qO- --timeout=5 https://www.bbc.co.uk/sounds 2>&1 | head -2' || true
echo

echo "--- /tmp/gluetun.json (if present, may hold persisted state) ---"
sudo podman exec radiobox-gluetun ls -la /tmp/gluetun /gluetun /tmp 2>&1 | head -20

echo "--- gluetun container env (relevant subset) ---"
sudo podman inspect radiobox-gluetun --format '{{range .Config.Env}}{{println .}}{{end}}' 2>&1 | grep -Ei 'vpn|openvpn|server|nordvpn|dns|firewall|health|update|server_country|server_hostname' | head -30
REMOTE
