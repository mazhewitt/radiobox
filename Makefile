SHELL := /usr/bin/env bash

.DEFAULT_GOAL := help

.PHONY: help test-all test-local test-lima test-utm test-iter deploy-utm

help: ## Show available targets.
	@awk 'BEGIN { FS = ":.*##"; printf "Radiobox test targets:\n" } /^[a-zA-Z0-9_-]+:.*##/ { printf "  %-16s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)

test-all: ## Run the full layered laptop suite from scratch: local, disposable Lima, UTM. Use before merging.
	@./deploy/test-all.sh all

test-local: ## Run local isolated unit and mocked component tests only.
	@./deploy/test-all.sh local

test-lima: ## Run the disposable Lima-backed live integration stage only.
	@./deploy/test-all.sh lima

test-utm: ## Run developer-managed UTM full audio/wake-word e2e only.
	@./deploy/test-all.sh utm

test-iter: ## Fast dev iteration: reuse Lima VM + cached images, skip UTM. Pass REBUILD=resolver,orchestrator etc to force rebuilds; REBUILD=all rebuilds everything.
	@LIMA_KEEP_INSTANCE=1 LIMA_REBUILD_IMAGES="$(REBUILD)" SKIP_UTM_E2E=1 ./deploy/test-all.sh all

deploy-utm: ## Deploy latest local build to the UTM dev VM. Pass REBUILD=all to rebuild every image, REBUILD=orchestrator,resolver (default) to rebuild just those.
	@$(if $(REBUILD),REBUILD="$(REBUILD)") ./deploy/deploy-utm.sh
