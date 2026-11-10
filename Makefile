SHELL := /usr/bin/env bash

.DEFAULT_GOAL := help

.PHONY: help test-all test-local test-vm test-from-scratch-deployment podman-check setup-dev-host deploy-vm verify-vm test-pi-connection deploy-pi update-pi verify-pi verify-pi-full verify-vm-full verify-pi-asr verify-vm-asr trace-pi trace-vm canned list-whatsapp-groups-pi list-whatsapp-groups-vm pair-whatsapp-pi pair-whatsapp-vm stop-whatsapp-pi stop-whatsapp-vm asr-server-dev bootstrap-macstudio deploy-macstudio spotify-auth

help: ## Show available targets.
	@awk 'BEGIN { FS = ":.*##"; printf "Radiobox test targets:\n" } /^[a-zA-Z0-9_-]+:.*##/ { printf "  %-24s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)

test-all: ## Run the full laptop regression: local unit/mocked tests, then VM full audio/wake-word e2e. Use before merging. Defaults VM_HOST=radiobox-vm, VM_USER=mazhewitt; override for a different guest.
	@VM_HOST="$${VM_HOST:-radiobox-vm}" \
	 VM_USER="$${VM_USER:-mazhewitt}" \
	 ./deploy/test-all.sh all

test-local: ## Run local isolated unit and mocked component tests only.
	@./deploy/test-all.sh local

test-contracts: ## Resolver-generated contract fixtures: snapshot check on the resolver side (CI=1 so a missing file fails), conformance + consumers on the orchestrator side.
	@cd resolver && npm run test:contract
	@cargo test -p radiobox-orchestrator --lib contracts

test-vm: ## Run developer-managed VM full audio/wake-word e2e only. Defaults VM_HOST=radiobox-vm, VM_USER=mazhewitt; override for a different guest.
	@VM_HOST="$${VM_HOST:-radiobox-vm}" \
	 VM_USER="$${VM_USER:-mazhewitt}" \
	 ./deploy/test-all.sh vm

test-from-scratch-deployment: ## Structural deploy check (= deploy-vm + test-all against the Fusion dev VM). Run for structural bootstrap changes to update.yml.
	@$(MAKE) deploy-vm
	@$(MAKE) test-all

podman-check: ## Fail fast if the local Podman machine isn't reachable (macOS only). Image builds shell out to `podman build`/`save` on localhost, so a stopped machine otherwise fails minutes into a deploy with a cryptic "connection refused" socket error.
	@if [ "$$(uname)" = "Darwin" ] && ! podman info >/dev/null 2>&1; then \
		echo "✗ podman is not reachable — the local Podman machine is probably not running."; \
		echo "  Run 'podman machine start' and retry."; \
		exit 1; \
	fi

setup-dev-host: ## One-shot, idempotent macOS dev-host setup for the Fusion dev VM (tooling, vmnet8 NAT, SSH, Debian guest, dev ASR port, test deps). Assumes VMware Fusion is installed. See deploy/fusion/setup-host.sh.
	@bash deploy/fusion/setup-host.sh

deploy-vm: podman-check ## Deploy latest local build to the Fusion dev VM. Image tags include the git short SHA (and -dirty-<epoch> on a dirty tree), so any commit auto-invalidates the build cache and ships fresh. Defaults VM_HOST=radiobox-vm, VM_USER=mazhewitt; override for a different guest.
	@VM_HOST="$${VM_HOST:-radiobox-vm}" \
	 VM_USER="$${VM_USER:-mazhewitt}" \
	 ./deploy/fusion/deploy.sh

verify-vm: ## Verify the Radiobox stack on the Fusion dev VM (mirrors verify-pi). read-only: no service is restarted.
	@cd deploy/ansible && ansible-playbook verify.yml -e target=laptop_vms --limit radiobox-vm

verify-vm-full: ## Verify the Fusion dev VM including the recovery probes. INVASIVE: restarts the gluetun/bbc/resolver slice and wakeword in fixture mode.
	@cd deploy/ansible && ansible-playbook verify.yml -e target=laptop_vms -e verify_invasive=true --limit radiobox-vm

test-pi-connection: ## Verify SSH/Ansible connectivity to the Pi 5 satellite (no sudo required).
	@cd deploy/ansible && ansible pi -m ping --timeout 10 -i inventory/hosts.yml -e ansible_become=false

deploy-pi: podman-check ## Bootstrap the full Radiobox Podman/Quadlet stack on the Pi 5 satellite.
	@cd deploy/ansible && ansible-playbook bootstrap.yml -e target=pi --limit pi

update-pi: podman-check ## Push the latest local build to the Pi 5 satellite (skips bootstrap-only steps).
	@cd deploy/ansible && ansible-playbook update.yml -e target=pi --limit pi

verify-pi: ## Verify the Radiobox stack on the Pi 5 satellite (all six containers healthy). read-only: no service is restarted.
	@cd deploy/ansible && ansible-playbook verify.yml -e target=pi --limit pi

verify-pi-full: ## Verify the Pi 5 satellite including the recovery probes. INVASIVE: restarts the gluetun/bbc/resolver slice and wakeword in fixture mode — not for a live household.
	@cd deploy/ansible && ansible-playbook verify.yml -e target=pi -e verify_invasive=true --limit pi

verify-pi-asr: ## Preflight: confirm the Pi can TCP-connect to the Mac Studio ASR endpoint. MUST pass before deploy-pi (ASR is now mandatory — see openspec/changes/remove-voice-intent-audio-path/).
	@cd deploy/ansible && ansible-playbook verify-asr.yml -i inventory/hosts.yml --limit radiobox-pi

verify-vm-asr: ## Preflight: confirm the Fusion dev VM can TCP-connect to the laptop ASR endpoint. Run before `make test-vm` if ASR-bearing scenarios are exercised.
	@cd deploy/ansible && ansible-playbook verify-asr.yml -i inventory/hosts.yml --limit radiobox-vm

trace-pi: ## Stream merged logs from one /listen turn on the Pi: orchestrator + wakeword + piper + resolver (Pi) and ASR LaunchDaemon (Mac Studio). Each line is prefixed [host/container] LAYER. Ctrl-C to stop.
	@./scripts/trace.sh pi

trace-vm: ## Stream merged logs from one /listen turn on the Fusion dev VM: orchestrator + wakeword + piper + resolver. Laptop ASR (bare `make asr-server-dev`) tails in its own terminal.
	@./scripts/trace.sh vm

canned: ## Re-bake sounds/canned/*.wav from sounds/canned/manifest.toml via the tts/Containerfile Piper image. Run after editing the manifest, then commit the produced WAVs.
	@./scripts/bake-canned.sh

# Delivery to the Pi is the DEFAULT: a token left on the laptop is both a
# recovery footgun (Pi stays degraded while the operator believes it's fixed —
# see .scratch/spotify-refresh-token-revoked/03) and a refresh-token
# reuse-detection landmine. Local-write mode requires an explicit LOCAL=1.
spotify-auth: ## Run the PKCE OAuth bootstrap for the kitchen Spotify account and deliver the token to the Pi (PI_HOST=user@host to override, LOCAL=1 for a local ./spotify-token.json instead). Set CLIENT_ID env (Spotify developer app client_id).
	@: $${CLIENT_ID:?set CLIENT_ID to your Spotify developer app client_id (https://developer.spotify.com/dashboard)}; \
	 if [ -n "$$LOCAL" ]; then \
	   cargo run -p radiobox-orchestrator --bin spotify-auth -- --client-id "$$CLIENT_ID"; \
	 else \
	   PI_HOST="$${PI_HOST:-$${RADIOBOX_PI_SSH_USER:-mazhewitt}@$${RADIOBOX_PI_HOST:-radiobox-pi}}"; \
	   cargo run -p radiobox-orchestrator --bin spotify-auth -- --client-id "$$CLIENT_ID" --pi-host "$$PI_HOST"; \
	 fi

pair-hue: ## Pair the Hue Bridge and write ./hue-app-key.json (or HUE_OUT). Pass ARGS="--bridge <ip>" / "--import-existing <file>" / "--app-key <value>". For the imported `rusty_hue` file from pi3: ARGS="--import-existing ./hue-bridge-info.json".
	@cargo run -p radiobox-orchestrator --bin radiobox-hue-pair -- --out "$${HUE_OUT:-./hue-app-key.json}" $$ARGS

list-hue-zones: ## Print a lights.yaml zone skeleton for every Hue room/zone the bridge exposes. Reads ./hue-app-key.json (or HUE_OUT). Pass ARGS="--app-key-file <path>".
	@cargo run -q -p radiobox-orchestrator --bin radiobox-hue-zones -- --app-key-file "$${HUE_OUT:-./hue-app-key.json}" $$ARGS

rotate-hue: ## Re-pair the Hue bridge and update the SOPS-encrypted app_key (HUE_SOPS_GROUP=pi|laptop_vms). Behind a confirmation prompt; needs sops + jq. See docs/runbooks/hue-rekey.md.
	@bash deploy/scripts/rotate-hue.sh

train-picker: ## Re-train the picker classifier from sounds/manifest.toml, writing crates/radiobox-orchestrator/data/picker_weights.json. Run when the corpus changes meaningfully.
	@cargo run -p radiobox-orchestrator --example train_picker

record-voice-session: ## Record a labelled raw voice session (LABEL=name MINUTES=10, or MINUTES=10s) from the XVF via PipeWire; box is DEAF meanwhile; WAV → /usr/local/var/radiobox/turn-audit/voice-sessions/<date>-<label>/ (RADIOBOX_VOICE_SESSIONS_DIR overrides). Host: RADIOBOX_PI_HOST (default radiobox-pi).
	@bash deploy/scripts/record_voice_session.sh "$(LABEL)" "$(MINUTES)"

# Bridge runs sudo because podman exec needs root in the rootful Quadlet setup.
# Hosts: PI  uses RADIOBOX_PI_HOST (default radiobox-pi) + RADIOBOX_PI_SSH_USER (default mazhewitt).
#        VM  uses VM_HOST (default radiobox-vm) + VM_USER (default mazhewitt).
list-whatsapp-groups-pi: ## List WhatsApp group JIDs known to the Pi bridge (reads SQLite via podman exec).
	@PI_HOST="$${RADIOBOX_PI_HOST:-radiobox-pi}"; \
	 PI_USER="$${RADIOBOX_PI_SSH_USER:-mazhewitt}"; \
	 ssh "$$PI_USER@$$PI_HOST" "sudo bash -s" < deploy/scripts/whatsapp-list-groups.sh

list-whatsapp-groups-vm: ## List WhatsApp group JIDs known to the VM bridge (reads SQLite via podman exec).
	@VM_HOST="$${VM_HOST:-radiobox-vm}"; \
	 VM_USER="$${VM_USER:-mazhewitt}"; \
	 ssh "$$VM_USER@$$VM_HOST" "sudo bash -s" < deploy/scripts/whatsapp-list-groups.sh

# Pair targets start the bridge (idempotent), grab the latest QR from the
# journal, and render it as a PNG locally so you can scan it from the Jarvis
# iPhone. Run again to refresh. Run `stop-whatsapp-…` to halt cycling QRs
# between attempts (e.g., to wait out a WhatsApp rate-limit cooldown).
pair-whatsapp-pi: ## Restart Pi bridge (fresh QR channel) and render its current QR locally for scanning.
	@PI_HOST="$${RADIOBOX_PI_HOST:-radiobox-pi}"; \
	 PI_USER="$${RADIOBOX_PI_SSH_USER:-mazhewitt}"; \
	 ./deploy/scripts/whatsapp-pair.sh "$$PI_USER@$$PI_HOST"

pair-whatsapp-vm: ## Restart VM bridge (fresh QR channel) and render its current QR locally for scanning.
	@VM_HOST="$${VM_HOST:-radiobox-vm}"; \
	 VM_USER="$${VM_USER:-mazhewitt}"; \
	 ./deploy/scripts/whatsapp-pair.sh "$$VM_USER@$$VM_HOST"

stop-whatsapp-pi: ## Stop the Pi bridge (no QR cycling, no pairing attempts).
	@PI_HOST="$${RADIOBOX_PI_HOST:-radiobox-pi}"; \
	 PI_USER="$${RADIOBOX_PI_SSH_USER:-mazhewitt}"; \
	 ssh "$$PI_USER@$$PI_HOST" 'sudo systemctl stop radiobox-whatsapp.service'

stop-whatsapp-vm: ## Stop the VM bridge (no QR cycling, no pairing attempts).
	@VM_HOST="$${VM_HOST:-radiobox-vm}"; \
	 VM_USER="$${VM_USER:-mazhewitt}"; \
	 ssh "$$VM_USER@$$VM_HOST" 'sudo systemctl stop radiobox-whatsapp.service'

asr-server-dev: ## Run the laptop ASR server in release mode for VM clients to hit. Requires ggml-large-v3.bin (the prod model) at $$HOME/.cache/radiobox/models (download once from huggingface.co/ggerganov/whisper.cpp). Shares the prompt vocabulary file with prod (deploy/asr-vocabulary.txt).
	@MODEL="$${RADIOBOX_ASR_MODEL_PATH:-$$HOME/.cache/radiobox/models/ggml-large-v3.bin}"; \
	 BIND="$${RADIOBOX_ASR_BIND_ADDR:-0.0.0.0:8645}"; \
	 PROMPT="$${RADIOBOX_ASR_INITIAL_PROMPT:-$$(cat deploy/asr-vocabulary.txt)}"; \
	 if [ ! -f "$$MODEL" ]; then \
	   echo "missing model: $$MODEL"; \
	   echo "download with: mkdir -p $$(dirname $$MODEL) && curl -L -o $$MODEL https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3.bin"; \
	   exit 1; \
	 fi; \
	 echo "asr-server: model=$$MODEL bind=$$BIND prompt='$$PROMPT'"; \
	 MODEL_ID="$${RADIOBOX_ASR_MODEL_ID:-whisper.cpp/$$(basename $$MODEL .bin)}"; \
	 RADIOBOX_ASR_MODEL_PATH="$$MODEL" RADIOBOX_ASR_MODEL_ID="$$MODEL_ID" RADIOBOX_ASR_BIND_ADDR="$$BIND" RADIOBOX_ASR_INITIAL_PROMPT="$$PROMPT" cargo run --release -p radiobox-asr-server --bin radiobox-asr-server

bootstrap-macstudio: ## One-shot: install the sudoers fragment on Mac Studio so subsequent `make deploy-macstudio` runs are non-interactive. Prompts once for the sudo password.
	@cd deploy/ansible && ansible-playbook bootstrap_macstudio.yml -e target=mac_studios --limit MazdasMacStudio --ask-become-pass

deploy-macstudio: ## Build the macOS asr-server binary and deploy it to Mac Studio (LaunchDaemon via Ansible). Idempotent — re-runs are no-ops when the binary, model, and plist are unchanged.
	@cargo build --release -p radiobox-asr-server --target aarch64-apple-darwin
	@cd deploy/ansible && ansible-playbook macstudio.yml -e target=mac_studios --limit MazdasMacStudio
