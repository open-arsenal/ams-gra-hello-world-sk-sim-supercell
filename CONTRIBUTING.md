# Contributing to SuperCell

## Prerequisites

Install the following tools for container and version-control operations:

- [Podman](https://podman.io/getting-started/installation) (or Docker)
- [podman-compose](https://github.com/containers/podman-compose) (`pip install podman-compose`)
- Git
- GNU Make

For default native host execution (`CONTAINER=0`), install the following tools:

- Rust toolchain matching [`rust-toolchain.toml`](rust-toolchain.toml) (`rustfmt` and `clippy`)
- `cargo-audit` and `cargo-deny` (used by `make audit`)
- `cargo-about` (used by `make licenses` to generate `THIRD_PARTY_LICENSES.html`)
- Optional: Python 3.11+ (used only by debugging scripts in `scripts/`)

For containerized execution (`CONTAINER=1`) and continuous integration, `make build-builder-image` builds `supercell-dev:latest` and `supercell-builder:latest` from [`Containerfile`](Containerfile). Those images include the AlmaLinux base image, the pinned Rust toolchain from [`rust-toolchain.toml`](rust-toolchain.toml) (`rustfmt` and `clippy`), `cargo-audit`, `cargo-deny`, and `cargo-about`.

## Building and testing locally

SuperCell uses the Unified Makefile Contract (`CONTAINER ?= 0` in [`Makefile`](Makefile)). By default, Make targets run directly on the host. When `CONTAINER=1` is set, Make runs commands inside the `supercell-dev:latest` Podman container with the repository mounted at `/workspace`.

Before building, checking, formatting, or testing, `ensure-sleet` checks whether `sleet/sleet-client` exists. If it is absent, `ensure-sleet` populates `sleet/` from `/build/sleet` (inside the builder container) or clones `SLEET_REPO` at `SLEET_VERSION`. Container builds (`podman build -f Containerfile .`) fetch `SLEET_REPO` at `SLEET_REF` directly inside the `Containerfile` without host pre-staging.

```bash
# Run the full verification gate (check, test, and audit) before opening a Merge Request (MR)
make gate

# Run the fast verification gate (check-fast and test-fast) during iteration
make gate-fast

# Compile the workspace in debug mode (cargo build --locked --workspace)
make build

# Check formatting and Clippy lints (cargo fmt --check and cargo clippy -D warnings)
make check-fast

# Check formatting, Clippy lints, and rustdoc generation
make check

# Run library and binary unit tests
make test-fast

# Compile the workspace and run the full workspace test suite
make test

# Format all workspace crates
make fmt

# Verify root governance files and run cargo-audit and cargo-deny checks
make audit

# Generate THIRD_PARTY_LICENSES.html with cargo-about
make licenses

# Build workspace rustdoc HTML into docs/html
make doc

# Remove build artifacts, generated docs, license reports, and Software Bill of Materials (SBOM) files
make clean
```

| Target | Command / behavior |
|---|---|
| `make gate` | Runs `check`, `test`, and `audit`. Run this target before opening an MR. |
| `make gate-fast` | Runs `check-fast` and `test-fast` for fast local feedback. |
| `make build` | Runs `ensure-sleet` and compiles the workspace (`cargo build --locked --workspace`). |
| `make check-fast` | Runs `ensure-sleet`, checks formatting (`cargo fmt --all -- --check`), and runs Clippy (`cargo clippy --locked --workspace --all-targets -- -D warnings`). |
| `make check` | Runs `check-fast` and builds workspace rustdoc documentation (`cargo doc --locked --workspace --no-deps --document-private-items`). |
| `make test-fast` | Runs `ensure-sleet` and executes library and binary unit tests (`cargo test --locked --workspace --lib --bins`). |
| `make test` | Runs `ensure-sleet`, compiles the workspace (`cargo build --locked --workspace`), and runs the full workspace test suite (`cargo test --locked --workspace`). |
| `make fmt` | Runs `ensure-sleet` and formats all workspace crates (`cargo fmt --all`). |
| `make audit` | Verifies that `LICENSE` (or `LICENSE.md`), `INTENT.md`, and `CONTRIBUTING.md` exist at the repository root, then runs `cargo audit` and `cargo deny check --config .cargo/deny.toml`. |
| `make licenses` | Generates `THIRD_PARTY_LICENSES.html` (`cargo about generate --config .cargo/about.toml .cargo/about.hbs > THIRD_PARTY_LICENSES.html`). |
| `make doc` | Runs `ensure-sleet`, builds workspace rustdoc documentation (`cargo doc --locked --workspace --no-deps --document-private-items`), and copies `target/doc` to `docs/html`. |
| `make clean` | Removes `target`, `dist`, `build`, `.cache`, `tmp`, `docs/html`, `THIRD_PARTY_LICENSES.html`, and `sbom-*.cdx.json`. |

### Containerized execution and image builds

To run verification targets inside the Podman development container or build container images locally:

```bash
# Build the builder and development container images (supercell-builder:latest and supercell-dev:latest)
make build-builder-image

# Run verification gates inside supercell-dev:latest
make gate-fast CONTAINER=1
make gate CONTAINER=1

# Build the production runtime container image (supercell:latest)
make build-runtime-image
make image

# Build the JSBSim flight dynamics container image (supercell-jsbsim:latest)
make build-jsbsim-image
```

### Running the stack locally

Use the Compose targets to run SuperCell, the JSBSim flight dynamics containers, and the local monitoring stack:

```bash
# Start the configured runtime and JSBSim images (compose.yaml)
make compose-up

# Build the runtime image from local source and start the stack (compose.yaml and compose.build.yaml)
make compose-build-up

# Start or stop the development Compose overlay (compose.yaml and compose.dev.yaml)
make compose-dev-up
make compose-dev-down

# Start or stop the Prometheus and Grafana metrics stack (compose.metrics.yaml)
make compose-metrics-up
make compose-metrics-down
```

The default scenario in [`config/default.toml`](config/default.toml) and [`compose.yaml`](compose.yaml) runs 3 moving JSBSim-backed aircraft (1 blue ownship `Eagle-1` and 2 red bandits `Bandit-1` and `Bandit-2`) and 1 static site (`FM-95.3`). SuperCell publishes Distributed Interactive Simulation (DIS) `EntityState` Protocol Data Units (PDUs) over User Datagram Protocol (UDP) multicast (`239.1.2.3:21100`).

## Code style and testing guidelines

### Code style and linting

- Format all Rust code with `rustfmt` (`make fmt`, configured with `edition = "2024"` in [`rustfmt.toml`](rustfmt.toml)).
- Resolve all compiler and Clippy warnings (`cargo clippy --locked --workspace --all-targets -- -D warnings`, configured with `all`, `pedantic`, `nursery`, and `cargo` deny lints in [`Cargo.toml`](Cargo.toml) and `doc-valid-idents` and `too-many-arguments-threshold = 8` in [`clippy.toml`](clippy.toml)).
- Document crate items and avoid `unsafe` code (`missing_docs = "deny"` and `unsafe_code = "forbid"` are enforced in [`Cargo.toml`](Cargo.toml)). Confirm that `make doc` (`cargo doc --locked --workspace --no-deps --document-private-items`) succeeds without warnings.
- Keep `Cargo.lock` synchronized with `Cargo.toml`. All build, test, lint, and documentation commands pass `--locked`.

### Testing guidelines

- Test observable behavior, edge cases, and failure paths rather than internal implementation details.
- Prefer inline fixtures, such as inline Tom's Obvious, Minimal Language (TOML) strings, over external files.
- Do not grep source code, logs, or command output as test assertions.
- Do not test file existence or repository directory structure in unit or integration tests.
- Cover one logical concept per test with a descriptive name.
- Use mocks or test doubles only for isolated unit tests. Exercise real interfaces in integration tests (`tests/`).

## Merge request guidelines

Before opening an MR, verify the following requirements:

1. **Full gate passes:** Run `make gate` (`make gate-fast` during iteration). Confirm that all checks, tests, and audits succeed.
2. **Code is formatted and warning-free:** Run `make fmt` and `make check`. Confirm that Clippy (`-D warnings`) and `cargo doc` report zero warnings.
3. **Tests cover the change:** Add or update behavioral tests in `src/` or `tests/` for new logic and failure paths.
4. **Documentation is updated:** When changing configuration, interfaces, or runtime behavior, update [`README.md`](README.md) and affected files under `docs/` ([`docs/architecture.md`](docs/architecture.md), [`docs/building-images.md`](docs/building-images.md), [`docs/configuration.md`](docs/configuration.md), [`docs/contracts.md`](docs/contracts.md), [`docs/coordinate-pipeline.md`](docs/coordinate-pipeline.md), [`docs/decisions.md`](docs/decisions.md), [`docs/dis-entity-state-pdu.md`](docs/dis-entity-state-pdu.md), [`docs/jsbsim-fdm-mapping.md`](docs/jsbsim-fdm-mapping.md), [`docs/troubleshooting.md`](docs/troubleshooting.md), and [`docs/compliance`](docs/compliance)).
5. **Commit messages are clear:** Describe what changed and why.

On merge requests and `main`, the CI pipeline ([`.gitlab-ci.yml`](.gitlab-ci.yml) via `ci-components/hwsk-service`) runs the following stages:

- Builds multi-architecture (`amd64` and `arm64`) builder images.
- Runs `make gate` in the `validate` stage.
- Builds multi-architecture `supercell` runtime and `jsbsim` container images.
- Runs container scanning, secret detection, Static Application Security Testing (SAST), and Infrastructure as Code (IaC) SAST in the `security` stage.
- Assembles multi-architecture image manifests.
- Generates CycloneDX SBOM artifacts for the runtime, builder, and `jsbsim` images.

All required CI jobs must pass before merge.

## Licensing

SuperCell is licensed under the Apache License 2.0. See [`LICENSE`](LICENSE) and [`INTENT.md`](INTENT.md).

Third-party dependencies fall into two categories:

- **Rust crates:** Audited by `cargo deny` ([`.cargo/deny.toml`](.cargo/deny.toml)) and `cargo audit` in `make audit`. `make licenses` runs `cargo-about` ([`.cargo/about.toml`](.cargo/about.toml) and [`.cargo/about.hbs`](.cargo/about.hbs)) to generate `THIRD_PARTY_LICENSES.html`.
- **Non-crate dependencies** (`jsbsim`): Declared in [`dependencies.json`](dependencies.json) and tracked in `LICENSES/<name>/` with `LICENSES/<name>/LICENSE` and `LICENSES/<name>/README.md`. The `README.md` file uses YAML Ain't Markup Language (YAML) front matter with `LICENSE:` (Software Package Data Exchange (SPDX) identifier) and `SOURCE:` (upstream URL).

When adding a new non-crate dependency:

1. Create `LICENSES/<name>/LICENSE` with the dependency's license text.
2. Create `LICENSES/<name>/README.md` with YAML front matter setting `LICENSE:` (SPDX identifier) and `SOURCE:` (upstream URL at the pinned version).
3. Add a corresponding entry (`name`, `version`, `license`, `source`, `modified`, `modifications`) to [`dependencies.json`](dependencies.json).
4. If the dependency is licensed under the GNU Lesser General Public License (LGPL), include its build recipe and source modification instructions in the repository and release bundle (see [`jsbsim/Containerfile`](jsbsim/Containerfile) and [`LICENSES/jsbsim/README.md`](LICENSES/jsbsim/README.md)).
