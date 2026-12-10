# Changelog

All notable changes to Hello World Starter Kit (HWSK) `sim/supercell` will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Calendar Versioning](https://calver.org/) (`vYYYY.MM.NN`).

## [v2026.11.01](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/releases/v2026.11.01) ([diff](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/compare/v2026.10.02...v2026.11.01))

### Added

- Periodic Universal Command and Control Interface (UCI) v2.5 `ServiceStatus` publication on `mission.service-status`.
- Non-intrusive `jsbsim-healthcheck` probe and container healthchecks with `service_healthy` startup ordering and `restart: unless-stopped` policies in `compose.yaml`.
- Project icon asset (`docs/supercell-icon.png`).

### Changed

- Upgraded container base images to AlmaLinux 10.2.
- Upgraded Rust to `1.98.1`, JSBSim to `v1.3.3`, and Cargo workspace dependencies.
- Upgraded metrics stack images to Prometheus `v3.15.0` and Grafana `13.2.2`.
- Made `Containerfile` self-contained by fetching `sleet` internally during container builds.
- Defaulted `admin_bind_addr` to `127.0.0.1:21300` and added the `SUPERCELL_ADMIN_ADDRESS` environment override (`0.0.0.0` in `Containerfile`).

### Fixed

- Added periodic Prometheus metric upkeep so histogram metrics drain continuously between scrapes.
- Exited cleanly with status `0` when `SIGTERM` or `SIGINT` is received while waiting for JSBSim startup.
- Batched JSBSim waypoint control writes and paced the simulation loop on a monotonic schedule to eliminate long-running 5 Hz tick drift.

### Security

- Configured the JSBSim runtime container to run as non-root user `jsbsim` (`UID 1000`).

## [v2026.10.02](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/releases/v2026.10.02) ([diff](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/compare/v2026.10.01...v2026.10.02))

### Changed

- Changed the default simulated static FM broadcast station callsign in `config/default.toml` to `FM-95.3`.
- Pinned `sleet` dependency resolution to explicit release tags across build workflows.
- Standardized `CONTRIBUTING.md` to HWSK conventions.

### Fixed

- Froze JSBSim fuel consumption and initialized full tank reserves at startup for long-running simulations.

### Security

- Verified `rustup-init` and JSBSim source archive downloads with SHA-256 checksums.
- Restricted anonymous Grafana access in `compose.metrics.yaml` to `Viewer`.

## [v2026.10.01](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/releases/v2026.10.01) ([diff](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/compare/v2026.09.01...v2026.10.01))

### Added

- Unified HWSK `Makefile` workflow and devcontainer configuration.
- Third-party license report (`THIRD_PARTY_LICENSES.html`) generation and bundling in release archives.

### Changed

- Upgraded Rust to `1.95.0` and enforced locked Cargo builds.
- Adopted shared CI pipelines with multi-architecture JSBSim image builds and CycloneDX Software Bill of Materials (SBOM) generation.
- Upgraded metrics stack images to Prometheus `v3.13.4` and Grafana `13.0.11`.

## [v2026.09.01](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/releases/v2026.09.01) ([diff](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/compare/v2026.06.01...v2026.09.01))

### Added

- Multi-architecture (`linux/amd64` and `linux/arm64`) container builds and CycloneDX SBOM generation.
- Standalone native `supercell` binaries and per-architecture runtime and developer kit release archives.

### Security

- Upgraded Rust dependencies (including `rustls` `0.23.45`) to remediate security advisories.

## [v2026.06.01](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/releases/v2026.06.01)

### Added

- Initial release.

---

## Releases

- **[v2026.11.01](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/releases/v2026.11.01)** ([diff](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/compare/v2026.10.02...v2026.11.01))
- **[v2026.10.02](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/releases/v2026.10.02)** ([diff](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/compare/v2026.10.01...v2026.10.02))
- **[v2026.10.01](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/releases/v2026.10.01)** ([diff](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/compare/v2026.09.01...v2026.10.01))
- **[v2026.09.01](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/releases/v2026.09.01)** ([diff](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/compare/v2026.06.01...v2026.09.01))
- **[v2026.06.01](https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/releases/v2026.06.01)**

[v2026.11.01]: https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/compare/v2026.10.02...v2026.11.01
[v2026.10.02]: https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/compare/v2026.10.01...v2026.10.02
[v2026.10.01]: https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/compare/v2026.09.01...v2026.10.01
[v2026.09.01]: https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/compare/v2026.06.01...v2026.09.01
[v2026.06.01]: https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/sim/supercell/-/releases/v2026.06.01
