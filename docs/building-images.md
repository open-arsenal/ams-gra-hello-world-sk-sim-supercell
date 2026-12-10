# Building Container Images

If you do not have access to the remote registry (`registry.gitlab.com`) or prefer to compile and build the project from source, you can build the container images locally before starting the environment.

## 1. Resolve Dependencies

`supercell` relies on the `sleet` crates. You must clone the `sleet` repository into the `supercell` directory so the Rust compiler can find the local paths specified in `Cargo.toml`.

Container builds (`podman build -f Containerfile .`) are standalone and fetch `SLEET_REPO` at `SLEET_REF` inside the `Containerfile`. For native host builds from the `sim/supercell` directory, run `make ensure-sleet` (which clones `SLEET_REPO` at `SLEET_VERSION`), or clone directly:

```bash
git clone --depth 1 --branch v2026.11.01 https://gitlab.com/open-arsenal/ams-gra/hello-world-sk/infra/sleet.git sleet
```

*(Note: Ensure you add `sleet/` to your local `.git/info/exclude` if you plan to make local commits to `supercell`, as nested git repositories can cause tracking issues).*

## 2. Build the Images

Run the following command from the root of the project to build all required images:

```bash
podman-compose -f compose.yaml -f compose.build.yaml build
```

## 3. Start the Environment

Once the build process completes and the images are available locally, you can start the environment normally:

```bash
podman-compose up -d
```
