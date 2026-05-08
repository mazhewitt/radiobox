SHELL := /usr/bin/env bash

.DEFAULT_GOAL := help

.PHONY: help test-all test-local test-utm test-from-scratch-deployment deploy-utm verify-utm test-pi-connection deploy-pi update-pi verify-pi canned

help: ## Show available targets.
	@awk 'BEGIN { FS = ":.*##"; printf "Radiobox test targets:\n" } /^[a-zA-Z0-9_-]+:.*##/ { printf "  %-24s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)

test-all: ## Run the full laptop regression: local unit/mocked tests, then UTM full audio/wake-word e2e. Use before merging.
	@./deploy/test-all.sh all

test-local: ## Run local isolated unit and mocked component tests only.
	@./deploy/test-all.sh local

test-utm: ## Run developer-managed UTM full audio/wake-word e2e only.
	@./deploy/test-all.sh utm

test-from-scratch-deployment: ## Validate bootstrap path: create disposable Lima instance, apply bootstrap.yml, verify Quadlet stack, tear down. Run when deploy/ansible/**, bootstrap_lima_vm.py, or Quadlet units change.
	@./deploy/test-from-scratch.sh

deploy-utm: ## Deploy latest local build to the UTM dev VM. Image tags include the git short SHA (and -dirty-<epoch> on a dirty tree), so any commit auto-invalidates the build cache and ships fresh.
	@./deploy/utm/deploy.sh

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

canned: ## Re-bake sounds/canned/*.wav from sounds/canned/manifest.toml via the tts/Containerfile Piper image. Run after editing the manifest, then commit the produced WAVs.
	@./scripts/bake-canned.sh
