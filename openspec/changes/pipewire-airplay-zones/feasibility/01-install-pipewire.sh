#!/usr/bin/env bash
# Gate 1.1 (part a): install PipeWire + WirePlumber + RAOP module + tooling.
# Throwaway host install for the probe only — NOT the deployment path.
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p logs

echo "== installing PipeWire stack (sudo apt) =="
sudo apt-get update
# pipewire        - the daemon
# wireplumber     - the session/policy manager
# pipewire-pulse  - PA-compat socket (lets paplay/librespot connect later)
# pipewire-audio  - audio SPA plugins incl. the RAOP module on modern Debian/Ubuntu
# libspa-0.2-modules / pipewire-modules - extra SPA + module set (RAOP lives here on some releases)
# wireplumber + pipewire-bin give wpctl/pw-cli/pw-play/pw-dump
# openssl/libssl - RAOP encryption
sudo apt-get install -y \
  pipewire pipewire-bin pipewire-pulse pipewire-audio wireplumber \
  libspa-0.2-modules pipewire-libcamera- 2>/dev/null || \
sudo apt-get install -y pipewire pipewire-bin pipewire-pulse wireplumber

echo "== checking the RAOP module is present =="
# Module file name varies: libpipewire-module-raop-sink.so
if find /usr/lib -name 'libpipewire-module-raop-sink.so' 2>/dev/null | grep -q .; then
  echo "PASS: RAOP sink module found:"
  find /usr/lib -name 'libpipewire-module-raop-sink.so'
else
  echo "FAIL: libpipewire-module-raop-sink.so not found."
  echo "  Try: apt-cache search pipewire | grep -i raop"
  echo "  On some distros it ships in a 'pipewire-modules-*' or 'pipewire-audio' package."
  exit 1
fi

echo "== versions =="
pipewire --version    | tee    logs/versions.txt
wireplumber --version | tee -a logs/versions.txt
wpctl --version       | tee -a logs/versions.txt || true

echo "== (re)starting the user PipeWire stack =="
systemctl --user daemon-reload || true
systemctl --user restart pipewire pipewire-pulse wireplumber || {
  echo "NOTE: if this is a headless VM with no user session bus, run under:"
  echo "  dbus-run-session -- bash -c 'pipewire & wireplumber & sleep 2; wpctl status'"
}
sleep 2
wpctl status | tee logs/wpctl-after-install.txt
echo "PASS: PipeWire stack installed and running."
