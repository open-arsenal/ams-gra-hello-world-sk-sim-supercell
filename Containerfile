# All build args — defined once at the top.
# CI overrides BUILDER_PREFIX/BUILDER_TAG to pull cached builder from registry.
ARG BUILD_IMAGE=quay.io/almalinuxorg/almalinux:10.1-20260129
ARG RUNTIME_IMAGE=quay.io/almalinuxorg/10-micro:10.1-20260129
ARG BUILDER_PREFIX=
ARG BUILDER_TAG=

# ---- Dev ----
FROM ${BUILD_IMAGE} AS dev

RUN dnf install -y gcc git make ca-certificates curl pkgconf-pkg-config && dnf clean all

COPY rust-toolchain.toml /tmp/rust-toolchain.toml
RUN RUST_VERSION=$(grep 'channel' /tmp/rust-toolchain.toml | awk -F'"' '{print $2}') \
    && case "$(uname -m)" in \
         x86_64) RUST_ARCH="x86_64-unknown-linux-gnu"; RUSTUP_SHA256="dda7234360b7f578ca8b0ddcb80145646fa61a67c1720a5abc7051b35c9fcb71" ;; \
         aarch64) RUST_ARCH="aarch64-unknown-linux-gnu"; RUSTUP_SHA256="15f6e4ce9f583b929c996c91562bad6d4454f3281de858b02cdfdef615fac433" ;; \
         *) echo "Unsupported architecture: $(uname -m)" >&2; exit 1 ;; \
       esac \
    && curl --proto '=https' --tlsv1.2 -sSf -o /tmp/rustup-init "https://static.rust-lang.org/rustup/archive/1.29.1/${RUST_ARCH}/rustup-init" \
    && echo "${RUSTUP_SHA256}  /tmp/rustup-init" | sha256sum -c - \
    && chmod +x /tmp/rustup-init \
    && /tmp/rustup-init -y --default-toolchain "${RUST_VERSION}" \
    && rm -f /tmp/rustup-init \
    && rm -f /tmp/rust-toolchain.toml

ENV PATH="/root/.cargo/bin:${PATH}"

RUN rustup component add rustfmt clippy \
    && cargo install cargo-audit --version 0.22.1 --locked \
    && cargo install cargo-deny --version 0.19.4 --locked \
    && cargo install cargo-about --version 0.9.0 --locked --features cli

ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH="/usr/local/cargo/bin:${PATH}"

RUN mv /root/.rustup /usr/local/rustup \
    && mv /root/.cargo /usr/local/cargo \
    && chmod -R a+rwX /usr/local/rustup /usr/local/cargo

# ---- Builder ----
FROM dev AS builder

WORKDIR /build

COPY Cargo.toml Cargo.lock ./
COPY .cargo/ .cargo/
COPY sleet/ sleet/
COPY src/ src/
COPY tests/ tests/
RUN cargo build --locked --workspace --release \
    && cargo doc --locked --workspace --no-deps --document-private-items \
    && cargo about generate --config .cargo/about.toml .cargo/about.hbs > THIRD_PARTY_LICENSES.html

# ---- Builder Cache ----
FROM ${BUILDER_PREFIX}builder${BUILDER_TAG} AS builder-cache

# ---- Runtime ----
FROM ${RUNTIME_IMAGE} AS runtime

# No package manager in micro — create non-root user manually.
RUN echo 'appuser:x:1000:1000::/home/appuser:/bin/sh' >> /etc/passwd && \
    echo 'appuser:x:1000:' >> /etc/group && \
    mkdir -p /home/appuser /config && chown 1000:1000 /home/appuser

COPY --from=builder-cache /build/target/release/supercell /usr/local/bin/supercell
COPY config/default.toml /config/default.toml

USER 1000

ENV SUPERCELL_ADMIN_PORT=21300

HEALTHCHECK --interval=2s --timeout=1s --start-period=30s --retries=3 \
  CMD supercell --health-check || exit 1

ENTRYPOINT ["/usr/local/bin/supercell"]
CMD ["--help"]
