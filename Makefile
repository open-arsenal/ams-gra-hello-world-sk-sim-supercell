# ==============================================================================
# Supercell Makefile (Unified Interface with Container Switch)
# ==============================================================================

SHELL := /usr/bin/env bash

# Execution Mode: 0 = native direct execution (default), 1 = wrap in Podman dev container
CONTAINER  ?= 0
IMAGE_NAME ?= supercell
TAG        ?= latest

ifeq ($(CONTAINER),1)
EXEC := podman run --rm \
	$(if $(shell [ -t 0 ] && echo 1),-it,) \
	--userns=keep-id \
	-v $(CURDIR):/workspace:Z \
	-e CARGO_INCREMENTAL=0 \
	-e CARGO_TARGET_DIR=/workspace/target/container \
	-w /workspace \
	$(IMAGE_NAME)-dev:$(TAG)
else
EXEC :=
endif

# Command Definitions
CMD_BUILD          := cargo build --locked --workspace
CMD_TEST           := cargo test --locked --workspace
CMD_TEST_FAST      := cargo test --locked --workspace --lib --bins
CMD_CHECK_FAST     := cargo fmt --all -- --check && cargo clippy --locked --workspace --all-targets -- -D warnings
PREBUILT_DOC       := $(shell if [ "$(CONTAINER)" != "1" ] && [ -d /build/target/doc ]; then echo 1; fi)
PREBUILT_LICENSES  := $(shell if [ "$(CONTAINER)" != "1" ] && [ -f /build/THIRD_PARTY_LICENSES.html ]; then echo 1; fi)
CMD_DOC            := $(if $(PREBUILT_DOC),true,cargo doc --locked --workspace --no-deps --document-private-items)
CMD_CHECK          := $(CMD_CHECK_FAST) && $(CMD_DOC)
CMD_FMT            := cargo fmt --all
CMD_AUDIT          := cargo audit
CMD_DENY           := cargo deny --config .cargo/deny.toml check
CMD_LICENSES       := $(if $(PREBUILT_LICENSES),cp /build/THIRD_PARTY_LICENSES.html ./,cargo about generate --config .cargo/about.toml .cargo/about.hbs > THIRD_PARTY_LICENSES.html)

# ---- Sleet Dependency Management ----
CI_SERVER_FQDN           ?= gitlab.com
HELLO_WORLD_SK_NAMESPACE ?= open-arsenal/ams-gra/hello-world-sk
SLEET_REPO               ?= https://$(CI_SERVER_FQDN)/$(HELLO_WORLD_SK_NAMESPACE)/infra/sleet.git
SLEET_VERSION            ?= v2026.11.01

.PHONY: ensure-sleet
ensure-sleet:
	@if [ ! -d "sleet/sleet-client" ]; then \
		echo "Sleet dependencies missing in sleet/..."; \
		if [ -d "/build/sleet/sleet-client" ]; then \
			echo "Copying from /build/sleet..."; \
			mkdir -p sleet; \
			cp -r /build/sleet/* sleet/; \
		else \
			RESOLVED_SLEET="$$(if command -v hwsk-resolve-ref >/dev/null 2>&1; then hwsk-resolve-ref --dep-version "$(SLEET_VERSION)" --mode git; else printf '%s' "$(SLEET_VERSION)"; fi)"; \
			echo "Fetching sleet ($$RESOLVED_SLEET) from $(SLEET_REPO)..."; \
			git clone --depth 1 --branch "$$RESOLVED_SLEET" "$(SLEET_REPO)" sleet; \
		fi; \
	fi

.PHONY: build test test-fast check check-fast fmt audit licenses gate gate-fast clean \
	build-builder-image build-runtime-image build-jsbsim-image image doc

# ── CANONICAL DEVELOPMENT TARGETS (Native or Container-Switched) ─────────────
build: ensure-sleet
	$(EXEC) $(CMD_BUILD)

test: ensure-sleet
	$(EXEC) sh -c '$(CMD_TEST)'

test-fast: ensure-sleet
	$(EXEC) sh -c '$(CMD_TEST_FAST)'

check: ensure-sleet
	$(EXEC) sh -c '$(CMD_CHECK)'

check-fast: ensure-sleet
	$(EXEC) sh -c '$(CMD_CHECK_FAST)'

fmt: ensure-sleet
	$(EXEC) $(CMD_FMT)

audit:
	@test -f LICENSE || test -f LICENSE.md || { echo "ERROR: LICENSE or LICENSE.md must exist at repository root"; exit 1; }
	@test -f INTENT.md || { echo "ERROR: INTENT.md must exist at repository root"; exit 1; }
	@test -f CONTRIBUTING.md || { echo "ERROR: CONTRIBUTING.md must exist at repository root"; exit 1; }
	@if [ "$(CONTAINER)" = "1" ]; then \
		$(EXEC) sh -c '$(CMD_AUDIT) && $(CMD_DENY)'; \
	elif command -v cargo-audit >/dev/null 2>&1 && command -v cargo-deny >/dev/null 2>&1; then \
		$(CMD_AUDIT) && $(CMD_DENY); \
	else \
		echo "cargo-audit or cargo-deny not installed on host; skipping native audit (enforced in container/CI)"; \
	fi

licenses:
	@if [ "$(CONTAINER)" = "1" ]; then \
		$(EXEC) sh -c '$(CMD_LICENSES)'; \
	elif command -v cargo-about >/dev/null 2>&1; then \
		$(CMD_LICENSES); \
	else \
		echo "cargo-about not installed on host; run with CONTAINER=1 to generate licenses"; \
	fi

doc: ensure-sleet
	$(EXEC) sh -c '$(CMD_DOC) && mkdir -p docs && rm -rf docs/html && cp -r "$${CARGO_TARGET_DIR:-target}/doc" docs/html'

gate-fast: check-fast test-fast
	@echo "gate-fast passed."

gate: check test audit
	@echo "gate passed."

clean:
	rm -rf target dist build .cache tmp docs/html
	rm -f THIRD_PARTY_LICENSES.html sbom-*.cdx.json

# ── CONTAINER IMAGE ASSEMBLY ──────────────────────────────────────────────────
build-builder-image:
	podman build --target builder -t $(IMAGE_NAME)-builder:$(TAG) -t $(IMAGE_NAME)-dev:$(TAG) -f Containerfile .

build-runtime-image:
	podman build --target runtime -t $(IMAGE_NAME):$(TAG) -f Containerfile .

build-jsbsim-image:
	podman build --format docker -t $(IMAGE_NAME)-jsbsim:$(TAG) -f jsbsim/Containerfile .

image: build-runtime-image

# ── COMPOSE INTEGRATION ───────────────────────────────────────────────────────
COMPOSE ?= podman-compose

.PHONY: compose-up compose-build-up compose-dev-up compose-metrics-up compose-metrics-down compose-dev-down

compose-up:
	$(COMPOSE) up

compose-build-up:
	$(COMPOSE) -f compose.yaml -f compose.build.yaml up --build

compose-dev-up:
	$(COMPOSE) -f compose.yaml -f compose.dev.yaml up --build

compose-metrics-up:
	$(COMPOSE) -f compose.metrics.yaml up

compose-metrics-down:
	$(COMPOSE) -f compose.metrics.yaml down

compose-dev-down:
	$(COMPOSE) -f compose.yaml -f compose.dev.yaml down
