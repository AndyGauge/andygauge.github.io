# Shortcuts for the Rust site generator (crates/site). `make` lists the targets.

# The prebuilt generator from `make install`, if there is one, else compile it.
SITE := $(if $(wildcard bin/site bin/site.exe),$(firstword $(wildcard bin/site bin/site.exe)),cargo run --release -p site --)
PORT ?= 4000

.DEFAULT_GOAL := help
.PHONY: help setup install serve serve-fast build build-fast bench test verify check post clean

help: ## List targets
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F':.*## ' '{printf "  %-11s %s\n", $$1, $$2}'

setup: ## Install the wasm target the canvas needs
	rustup target add wasm32-unknown-unknown

install: ## Download the prebuilt generator into bin/ (no Rust needed; VERSION=v0.2.0 to pin)
	./scripts/install-site.sh

serve: ## Dev server on PORT (default 4000), rebuilds and reloads on change
	$(SITE) serve --port $(PORT)

serve-fast: ## Dev server without compiling the canvas
	$(SITE) serve --port $(PORT) --no-wasm

build: ## Production build -> _site/
	$(SITE) build

build-fast: ## Build without compiling the canvas
	$(SITE) build --no-wasm

bench: ## Build 20 times and report each phase's min / median / max
	$(SITE) bench

test: ## Generator unit tests
	cargo test -p site

verify: ## Check linked andygauge.github.io/<project>/ pages are live (network)
	$(SITE) verify

check: test build verify ## What CI runs: test, build, verify

post: ## New post: make post TITLE="My title"
	@test -n "$(TITLE)" || { echo 'usage: make post TITLE="My title"'; exit 1; }
	$(SITE) new "$(TITLE)"

clean: ## Remove _site/, bin/ and cargo build output
	rm -rf _site bin
	-cargo clean
