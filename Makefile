SHELL := /usr/bin/env bash

.DEFAULT_GOAL := help

.PHONY: help test-all test-local test-utm test-from-scratch-deployment deploy-utm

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

deploy-utm: ## Deploy latest local build to the UTM dev VM. Pass REBUILD=all to rebuild every image, REBUILD=orchestrator,resolver (default) to rebuild just those.
	@$(if $(REBUILD),REBUILD="$(REBUILD)") ./deploy/utm/deploy.sh
