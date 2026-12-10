# SuperCell

[![Latest Release](https://img.shields.io/gitlab/v/release/open-arsenal/ams-gra/hello-world-sk/sim/supercell)](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/releases)
[![Pipeline Status](https://img.shields.io/gitlab/pipeline-status/open-arsenal/ams-gra/hello-world-sk/sim/supercell?branch=main)](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/pipelines)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](https://opensource.org/licenses/Apache-2.0)

> Supercell is a Rust-based simulation controller that drives JSBSim flight dynamics models over TCP and publishes entity state to the DIS network over UDP multicast.

## Table of Contents
- [Features](#features)
- [Prerequisites](#prerequisites)
- [Installation](#installation)
- [Configuration](#configuration)
- [Basic Usage](#basic-usage)
- [Supported Development Paths](#supported-development-paths)
- [Advanced Usage](#advanced-usage)
- [Architecture](#architecture)
- [Contributing](#contributing)
- [License](#license)

## Features

- Steps entities at a configurable tick rate
- Supports fixed (waypoint-following) and JSBSim-backed flight dynamics
- Publishes DIS `EntityState` PDUs over UDP multicast
- Configurable exercise ID, multicast address, and port
- Coordinate pipeline from geodetic to DIS ECEF with Euler orientation
- Optional FlightGear bridge for cockpit visualization and manual flight control

## Prerequisites

- Local Rust Toolchain matching `rust-toolchain.toml` (for host builds)
- Podman (for containerized builds and execution)
- GNU Make (for driving build and test targets)
- *Optional*: Python 3.11+ is needed only if using the debugging scripts in `scripts/`.

## Installation

```bash
git clone https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell.git
cd supercell
```

## Configuration

SuperCell is configured with a TOML file passed via `--config <path>`. The default scenario is at `config/default.toml`. 

See [docs/configuration.md](docs/configuration.md) for full configuration details.

## Basic Usage

The recommended approach is using Podman Compose to start the default scenario (1 blue ownship and 2 red bandits). 

If you are pulling pre-built images from a registry, ensure you are logged in first (replace `registry.gitlab.com` with your actual registry):

```bash
podman login registry.gitlab.com
podman-compose up -d
```

If you are not pulling from the remote registry and need to build the images locally instead, please see the [Building Container Images](docs/building-images.md) guide or use the build overlay:

```bash
make compose-build-up
```

**Expected Output:**

```text
2026-05-01T12:00:00.000000Z  INFO supercell: DIS publisher bound multicast_addr=239.1.2.3 port=21100
```

## Supported Development Paths

This repository adopts the Unified Makefile Contract (`CONTAINER ?= 0`) and supports four development workflows:

### 1. Direct Host Execution (Default)
Run validation and builds directly on the host using the local Rust toolchain:
```bash
make check       # Format, Clippy, and documentation checks
make test        # Run workspace test suite (unit and integration tests)
make gate-fast   # Fast iteration loop (check-fast + test-fast)
make gate        # Full validation gate (check + test + audit)
make build       # Compile workspace in debug profile
```
*Note: Container builds fetch `SLEET_REPO` at `SLEET_REF` directly inside `Containerfile`; native host targets copy from `/build/sleet` or clone `SLEET_REPO` at `SLEET_VERSION` via `make ensure-sleet`.*

### 2. Containerized Development (`CONTAINER=1`)
Wrap execution in a development container via Podman without installing local Rust tooling:
```bash
export CONTAINER=1
make gate-fast   # Executes check-fast and test-fast inside supercell-dev container
make gate        # Executes full validation gate inside container
```

### 3. Container Image Assembly
Build the multi-stage container images locally:
```bash
make build-runtime-image    # Build minimal production runtime image (supercell:latest)
make build-builder-image    # Build builder/dev images (supercell-builder:latest, supercell-dev:latest)
make build-jsbsim-image     # Build JSBSim flight dynamics container (supercell-jsbsim:latest)
make image                  # Alias to build-runtime-image
```

### 4. Devcontainer Integration
Open in VS Code Dev Containers or any OCI-compliant devcontainer CLI (`.devcontainer/devcontainer.json` targets the `dev` stage in `Containerfile`).

## Advanced Usage

To run directly from source and build locally in your host environment:

```bash
make build
make gate-fast
cargo run -- --config config/default.toml
```

Alternatively, to build and run using the development container (which mounts your source code and rebuilds inside the container without requiring local host dependencies):

```bash
make compose-dev-up
```

Note: If you run SuperCell via a container (e.g. `podman run`), `--network host` is required for DIS multicast transmission.

See the `docs/` folder for deeper architectural and reference details such as:
- [Design decisions](docs/decisions.md)
- [DIS EntityState reference](docs/dis-entity-state-pdu.md)
- [Coordinate pipeline](docs/coordinate-pipeline.md)
- [JSBSim ↔ FGNetFDM mapping](docs/jsbsim-fdm-mapping.md)

## Architecture

```mermaid
flowchart TD
    JSB[JSBSim instances] -->|TCP :21110, :21120, :21121| SC[SuperCell]
    FG[FlightGear controls] -->|FGNetCtrls UDP :21201| SC
    SC -->|FGNetFDM UDP :21202| FG
    SC -->|DIS EntityState UDP :21100| DIS[DIS network / consumers]
```

See [docs/architecture.md](docs/architecture.md) for component and data-flow details, and [docs/contracts.md](docs/contracts.md) for transport/interface contracts.

## Contributing

Contributions are welcome! Please see our [CONTRIBUTING.md](CONTRIBUTING.md) for the local verification workflow, code style guidelines, and merge request requirements.

## License

This project is licensed under the Apache License 2.0 - see the [LICENSE](LICENSE) and [INTENT.md](INTENT.md) files for details.

Third-party Rust crate licenses are audited in CI via `cargo deny`. The generated `THIRD_PARTY_LICENSES.html` is produced as a CI artifact and included in release bundles; it is not committed to this repository. Non-crate dependencies (e.g., [JSBSim](https://github.com/JSBSim-Team/jsbsim)) are tracked in `LICENSES/` with their license text and provenance.
