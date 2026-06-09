SHELL := /usr/bin/env bash

.DEFAULT_GOAL := help

.PHONY: help test-all test-local test-utm test-from-scratch-deployment deploy-utm verify-utm test-pi-connection deploy-pi update-pi verify-pi verify-pi-asr verify-utm-asr trace-pi trace-utm canned list-whatsapp-groups-pi list-whatsapp-groups-utm pair-whatsapp-pi pair-whatsapp-utm stop-whatsapp-pi stop-whatsapp-utm asr-server-dev bootstrap-macstudio deploy-macstudio spotify-auth

help: ## Show available targets.
	@awk 'BEGIN { FS = ":.*##"; printf "Radiobox test targets:\n" } /^[a-zA-Z0-9_-]+:.*##/ { printf "  %-24s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)

test-all: ## Run the full laptop regression: local unit/mocked tests, then UTM full audio/wake-word e2e. Use before merging. Defaults UTM_VM_HOST=radiobox-vm-host.local, UTM_VM_USER=mazdahewitt; override for a different guest.
	@UTM_VM_HOST="$${UTM_VM_HOST:-radiobox-vm-host.local}" \
	 UTM_VM_USER="$${UTM_VM_USER:-mazdahewitt}" \
	 ./deploy/test-all.sh all

test-local: ## Run local isolated unit and mocked component tests only.
	@./deploy/test-all.sh local

test-utm: ## Run developer-managed UTM full audio/wake-word e2e only. Defaults UTM_VM_HOST=radiobox-vm-host.local, UTM_VM_USER=mazdahewitt; override for a different guest.
	@UTM_VM_HOST="$${UTM_VM_HOST:-radiobox-vm-host.local}" \
	 UTM_VM_USER="$${UTM_VM_USER:-mazdahewitt}" \
	 ./deploy/test-all.sh utm

test-from-scratch-deployment: ## Validate bootstrap path: create disposable Lima instance, apply bootstrap.yml, verify Quadlet stack, tear down. Run when deploy/ansible/**, bootstrap_lima_vm.py, or Quadlet units change.
	@./deploy/test-from-scratch.sh

deploy-utm: ## Deploy latest local build to the UTM dev VM. Image tags include the git short SHA (and -dirty-<epoch> on a dirty tree), so any commit auto-invalidates the build cache and ships fresh. Defaults UTM_VM_HOST=radiobox-vm-host.local, UTM_VM_USER=mazdahewitt; override for a different guest.
	@UTM_VM_HOST="$${UTM_VM_HOST:-radiobox-vm-host.local}" \
	 UTM_VM_USER="$${UTM_VM_USER:-mazdahewitt}" \
	 ./deploy/utm/deploy.sh

verify-utm: ## Verify the Radiobox stack on the UTM dev VM (mirrors verify-pi).
	@cd deploy/ansible && ansible-playbook verify.yml -e target=laptop_vms --limit radiobox-vm

test-pi-connection: ## Verify SSH/Ansible connectivity to the Pi 5 satellite (no sudo required).
	@cd deploy/ansible && ansible pi -m ping --timeout 10 -i inventory/hosts.yml -e ansible_become=false

deploy-pi: ## Bootstrap the full Radiobox Podman/Quadlet stack on the Pi 5 satellite.
	@cd deploy/ansible && ansible-playbook bootstrap.yml -e target=pi --limit pi

update-pi: ## Push the latest local build to the Pi 5 satellite (skips bootstrap-only steps).
	@cd deploy/ansible && ansible-playbook update.yml -e target=pi --limit pi

verify-pi: ## Verify the Radiobox stack on the Pi 5 satellite (all six containers healthy).
	@cd deploy/ansible && ansible-playbook verify.yml -e target=pi --limit pi

verify-pi-asr: ## Preflight: confirm the Pi can TCP-connect to the Mac Studio ASR endpoint. MUST pass before deploy-pi (ASR is now mandatory — see openspec/changes/remove-voice-intent-audio-path/).
	@cd deploy/ansible && ansible-playbook verify-asr.yml -i inventory/hosts.yml --limit radiobox-pi

verify-utm-asr: ## Preflight: confirm the UTM dev VM can TCP-connect to the laptop ASR endpoint. Run before `make test-utm` if ASR-bearing scenarios are exercised.
	@cd deploy/ansible && ansible-playbook verify-asr.yml -i inventory/hosts.yml --limit radiobox-vm

trace-pi: ## Stream merged logs from one /listen turn on the Pi: orchestrator + wakeword + piper + resolver (Pi) and ASR LaunchDaemon (Mac Studio). Each line is prefixed [host/container] LAYER. Ctrl-C to stop.
	@./scripts/trace.sh pi

trace-utm: ## Stream merged logs from one /listen turn on the UTM dev VM: orchestrator + wakeword + piper + resolver. Laptop ASR (bare `make asr-server-dev`) tails in its own terminal.
	@./scripts/trace.sh utm

canned: ## Re-bake sounds/canned/*.wav from sounds/canned/manifest.toml via the tts/Containerfile Piper image. Run after editing the manifest, then commit the produced WAVs.
	@./scripts/bake-canned.sh

spotify-auth: ## Run the PKCE OAuth bootstrap for the kitchen Spotify account. Set CLIENT_ID env (Spotify developer app client_id) and optionally PI_HOST=user@host to scp the token inline.
	@: $${CLIENT_ID:?set CLIENT_ID to your Spotify developer app client_id (https://developer.spotify.com/dashboard)}; \
	 if [ -n "$$PI_HOST" ]; then \
	   cargo run -p radiobox-orchestrator --bin spotify-auth -- --client-id "$$CLIENT_ID" --pi-host "$$PI_HOST"; \
	 else \
	   cargo run -p radiobox-orchestrator --bin spotify-auth -- --client-id "$$CLIENT_ID"; \
	 fi

pair-hue: ## Pair the Hue Bridge and write ./hue-app-key.json (or HUE_OUT). Pass ARGS="--bridge <ip>" / "--import-existing <file>" / "--app-key <value>". For the imported `rusty_hue` file from pi3: ARGS="--import-existing ./hue-bridge-info.json".
	@cargo run -p radiobox-orchestrator --bin radiobox-hue-pair -- --out "$${HUE_OUT:-./hue-app-key.json}" $$ARGS

list-hue-zones: ## Print a lights.yaml zone skeleton for every Hue room/zone the bridge exposes. Reads ./hue-app-key.json (or HUE_OUT). Pass ARGS="--app-key-file <path>".
	@cargo run -q -p radiobox-orchestrator --bin radiobox-hue-zones -- --app-key-file "$${HUE_OUT:-./hue-app-key.json}" $$ARGS

rotate-hue: ## Re-pair the Hue bridge and update the SOPS-encrypted app_key (HUE_SOPS_GROUP=pi|laptop_vms). Behind a confirmation prompt; needs sops + jq. See docs/runbooks/hue-rekey.md.
	@bash deploy/scripts/rotate-hue.sh

train-picker: ## Re-train the picker classifier from sounds/manifest.toml, writing crates/radiobox-orchestrator/data/picker_weights.json. Run when the corpus changes meaningfully.
	@cargo run -p radiobox-orchestrator --example train_picker

# Bridge runs sudo because podman exec needs root in the rootful Quadlet setup.
# Hosts: PI  uses RADIOBOX_PI_HOST (default radiobox-pi) + RADIOBOX_PI_SSH_USER (default mazhewitt).
#        UTM uses UTM_VM_HOST (default radiobox-vm-host.local) + UTM_VM_USER (default mazdahewitt).
list-whatsapp-groups-pi: ## List WhatsApp group JIDs known to the Pi bridge (reads SQLite via podman exec).
	@PI_HOST="$${RADIOBOX_PI_HOST:-radiobox-pi}"; \
	 PI_USER="$${RADIOBOX_PI_SSH_USER:-mazhewitt}"; \
	 ssh "$$PI_USER@$$PI_HOST" "sudo bash -s" < deploy/scripts/whatsapp-list-groups.sh

list-whatsapp-groups-utm: ## List WhatsApp group JIDs known to the UTM bridge (reads SQLite via podman exec).
	@UTM_VM_HOST="$${UTM_VM_HOST:-radiobox-vm-host.local}"; \
	 UTM_VM_USER="$${UTM_VM_USER:-mazdahewitt}"; \
	 ssh "$$UTM_VM_USER@$$UTM_VM_HOST" "sudo bash -s" < deploy/scripts/whatsapp-list-groups.sh

# Pair targets start the bridge (idempotent), grab the latest QR from the
# journal, and render it as a PNG locally so you can scan it from the Jarvis
# iPhone. Run again to refresh. Run `stop-whatsapp-…` to halt cycling QRs
# between attempts (e.g., to wait out a WhatsApp rate-limit cooldown).
pair-whatsapp-pi: ## Start Pi bridge and render its current QR locally for scanning.
	@PI_HOST="$${RADIOBOX_PI_HOST:-radiobox-pi}"; \
	 PI_USER="$${RADIOBOX_PI_SSH_USER:-mazhewitt}"; \
	 ./deploy/scripts/whatsapp-pair.sh "$$PI_USER@$$PI_HOST"

pair-whatsapp-utm: ## Start UTM bridge and render its current QR locally for scanning.
	@UTM_VM_HOST="$${UTM_VM_HOST:-radiobox-vm-host.local}"; \
	 UTM_VM_USER="$${UTM_VM_USER:-mazdahewitt}"; \
	 ./deploy/scripts/whatsapp-pair.sh "$$UTM_VM_USER@$$UTM_VM_HOST"

stop-whatsapp-pi: ## Stop the Pi bridge (no QR cycling, no pairing attempts).
	@PI_HOST="$${RADIOBOX_PI_HOST:-radiobox-pi}"; \
	 PI_USER="$${RADIOBOX_PI_SSH_USER:-mazhewitt}"; \
	 ssh "$$PI_USER@$$PI_HOST" 'sudo systemctl stop radiobox-whatsapp.service'

stop-whatsapp-utm: ## Stop the UTM bridge (no QR cycling, no pairing attempts).
	@UTM_VM_HOST="$${UTM_VM_HOST:-radiobox-vm-host.local}"; \
	 UTM_VM_USER="$${UTM_VM_USER:-mazdahewitt}"; \
	 ssh "$$UTM_VM_USER@$$UTM_VM_HOST" 'sudo systemctl stop radiobox-whatsapp.service'

asr-server-dev: ## Run the laptop ASR server in release mode for UTM clients to hit. Requires ggml-base.en.bin at $$HOME/.cache/radiobox/models (download once from huggingface.co/ggerganov/whisper.cpp). Shares the prompt vocabulary file with prod (deploy/asr-vocabulary.txt).
	@MODEL="$${RADIOBOX_ASR_MODEL_PATH:-$$HOME/.cache/radiobox/models/ggml-base.en.bin}"; \
	 BIND="$${RADIOBOX_ASR_BIND_ADDR:-0.0.0.0:8645}"; \
	 PROMPT="$${RADIOBOX_ASR_INITIAL_PROMPT:-$$(cat deploy/asr-vocabulary.txt)}"; \
	 if [ ! -f "$$MODEL" ]; then \
	   echo "missing model: $$MODEL"; \
	   echo "download with: mkdir -p $$(dirname $$MODEL) && curl -L -o $$MODEL https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.en.bin"; \
	   exit 1; \
	 fi; \
	 echo "asr-server: model=$$MODEL bind=$$BIND prompt='$$PROMPT'"; \
	 RADIOBOX_ASR_MODEL_PATH="$$MODEL" RADIOBOX_ASR_BIND_ADDR="$$BIND" RADIOBOX_ASR_INITIAL_PROMPT="$$PROMPT" cargo run --release -p radiobox-asr-server --bin radiobox-asr-server

bootstrap-macstudio: ## One-shot: install the sudoers fragment on Mac Studio so subsequent `make deploy-macstudio` runs are non-interactive. Prompts once for the sudo password.
	@cd deploy/ansible && ansible-playbook bootstrap_macstudio.yml -e target=mac_studios --limit MazdasMacStudio --ask-become-pass

deploy-macstudio: ## Build the macOS asr-server binary and deploy it to Mac Studio (LaunchDaemon via Ansible). Idempotent — re-runs are no-ops when the binary, model, and plist are unchanged.
	@cargo build --release -p radiobox-asr-server --target aarch64-apple-darwin
	@cd deploy/ansible && ansible-playbook macstudio.yml -e target=mac_studios --limit MazdasMacStudio
