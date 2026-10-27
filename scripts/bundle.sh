#!/usr/bin/env bash
# scripts/bundle.sh — Produce a release artifact tar for supercell.
#
# Usage: scripts/bundle.sh <variant> <tag> <arch>
#   variant: "runtime" or "devkit"
#   tag:     release tag, e.g. "v2026.03.25"
#   arch:    architecture string, e.g. "amd64" or "arm64"
#
# Outputs: ./<project>-<tag>-<arch>.tar.gz or ./<project>-<tag>-devkit-<arch>.tar.gz
# Exit 0 on success, non-zero on failure.

set -euo pipefail

PROJECT="supercell"
VARIANT="${1:?Usage: bundle.sh <runtime|devkit> <tag> <arch>}"
TAG="${2:?Usage: bundle.sh <runtime|devkit> <tag> <arch>}"
ARCH="${3:?Usage: bundle.sh <runtime|devkit> <tag> <arch>}"
COMMIT="${CI_COMMIT_SHA:-$(git rev-parse HEAD)}"
SHORT_SHA="${CI_COMMIT_SHORT_SHA:-$(git rev-parse --short HEAD)}"
PIPELINE_URL="${CI_PIPELINE_URL:-local}"
CI_REGISTRY="${CI_REGISTRY:-registry.gitlab.com}"
HELLO_WORLD_SK_NAMESPACE="${HELLO_WORLD_SK_NAMESPACE:-open-arsenal/ams-gra/hello-world-sk}"
REGISTRY="${CI_REGISTRY_IMAGE:-${CI_REGISTRY}/${HELLO_WORLD_SK_NAMESPACE}/sim/supercell}"
CREATED_AT="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
BUILDER_IMAGE_REF="${REGISTRY}/builder:${TAG}"

if [[ "$VARIANT" != "runtime" && "$VARIANT" != "devkit" ]]; then
  echo "ERROR: variant must be 'runtime' or 'devkit', got '$VARIANT'" >&2
  exit 1
fi

if [[ "$VARIANT" == "devkit" ]]; then
  BUNDLE_DIR="${PROJECT}-${TAG}-devkit-${ARCH}"
  OUTPUT="${BUNDLE_DIR}.tar.gz"
else
  BUNDLE_DIR="${PROJECT}-${TAG}-${ARCH}"
  OUTPUT="${BUNDLE_DIR}.tar.gz"
fi

echo "=== Bundling ${PROJECT} ${TAG} (${VARIANT} / ${ARCH}) ==="

require_file() {
  local path="$1"
  if [[ ! -f "$path" ]]; then
    echo "ERROR: required file missing: $path" >&2
    exit 1
  fi
}

set_compose_image() {
  local path="$1"
  local image_name="$2"
  local image_ref="$3"
  sed -i -E 's|^( *image: ).*/'"${image_name}"':.*$|\1'"${image_ref}"'|' "$path"
}

ensure_image() {
  local image_ref="$1"
  if ! buildah inspect --type image "$image_ref" >/dev/null 2>&1; then
    echo "Pulling missing image: ${image_ref} (arch: ${ARCH})..."
    buildah pull --arch="${ARCH}" "$image_ref"
  fi
}

extract_licenses() {
  if [[ -f "THIRD_PARTY_LICENSES.html" ]]; then
    return 0
  fi

  echo "Extracting THIRD_PARTY_LICENSES.html from ${BUILDER_IMAGE_REF}..."
  local container_id=""

  ensure_image "${BUILDER_IMAGE_REF}"
  if ! container_id=$(buildah from --arch="${ARCH}" "${BUILDER_IMAGE_REF}"); then
    echo "ERROR: failed to create extraction container from ${BUILDER_IMAGE_REF}" >&2
    exit 1
  fi

  if buildah run "$container_id" test -f /build/THIRD_PARTY_LICENSES.html 2>/dev/null; then
    if ! buildah run "$container_id" cat /build/THIRD_PARTY_LICENSES.html > THIRD_PARTY_LICENSES.html; then
      buildah rm "$container_id" >/dev/null 2>&1 || true
      echo "ERROR: failed to extract /build/THIRD_PARTY_LICENSES.html from ${BUILDER_IMAGE_REF}" >&2
      exit 1
    fi
  else
    buildah copy "$container_id" .cargo /build/.cargo 2>/dev/null || true
    if ! buildah run "$container_id" sh -c 'cd /build && cargo about generate --config .cargo/about.toml .cargo/about.hbs' > THIRD_PARTY_LICENSES.html; then
      buildah rm "$container_id" >/dev/null 2>&1 || true
      echo "ERROR: failed to generate THIRD_PARTY_LICENSES.html from ${BUILDER_IMAGE_REF}" >&2
      exit 1
    fi
  fi

  buildah rm "$container_id" >/dev/null 2>&1 || true
}

# Clean
rm -rf "$BUNDLE_DIR" "$OUTPUT"
mkdir -p "${BUNDLE_DIR}/images"

# ── Save container images ─────────────────────────────────────────────────────
echo "Saving runtime images..."
ensure_image "${REGISTRY}:${TAG}"
buildah push "${REGISTRY}:${TAG}" "docker-archive:${BUNDLE_DIR}/images/${PROJECT}-${TAG}-${ARCH}.tar:${REGISTRY}:${TAG}"

ensure_image "${REGISTRY}/jsbsim:${TAG}"
buildah push "${REGISTRY}/jsbsim:${TAG}" "docker-archive:${BUNDLE_DIR}/images/${PROJECT}-jsbsim-${TAG}-${ARCH}.tar:${REGISTRY}/jsbsim:${TAG}"

if [[ "$VARIANT" == "devkit" ]]; then
  echo "Saving builder images..."
  ensure_image "${BUILDER_IMAGE_REF}"
  buildah push "${REGISTRY}/builder:${TAG}" "docker-archive:${BUNDLE_DIR}/images/${PROJECT}-builder-${TAG}-${ARCH}.tar:${REGISTRY}/builder:${TAG}"
fi

# ── Copy compose, config ──────────────────────────────────────────────────────
cp compose.yaml "${BUNDLE_DIR}/compose.yaml"
set_compose_image "${BUNDLE_DIR}/compose.yaml" "jsbsim" "${REGISTRY}/jsbsim:${TAG}"
set_compose_image "${BUNDLE_DIR}/compose.yaml" "supercell" "${REGISTRY}:${TAG}"
cp env.example "${BUNDLE_DIR}/env.example"
cp -r config "${BUNDLE_DIR}/config"

# Copy jsbsim/ (JSBSim Containerfile + patches) — required for LGPL compliance
cp -r jsbsim "${BUNDLE_DIR}/jsbsim"

# ── Assemble LICENSE/LICENSES/ and sboms/ directories ─────────────────────────
mkdir -p "${BUNDLE_DIR}/LICENSES" "${BUNDLE_DIR}/sboms"

extract_licenses

# Required contract files
require_file LICENSE
require_file LICENSES/jsbsim/LICENSE
require_file LICENSES/jsbsim/README.md
require_file THIRD_PARTY_LICENSES.html

# Project license at top-level
cp LICENSE "${BUNDLE_DIR}/LICENSE"

# Non-package-manager dependency licenses (e.g., jsbsim/)
cp -r LICENSES/jsbsim "${BUNDLE_DIR}/LICENSES/jsbsim"

# Auto-generated third-party license report under LICENSES/
cp THIRD_PARTY_LICENSES.html "${BUNDLE_DIR}/LICENSES/THIRD_PARTY_LICENSES.html"

# CycloneDX SBOMs (generated by CI sbom stage)
require_file sbom-runtime.cdx.json
cp sbom-runtime.cdx.json "${BUNDLE_DIR}/sboms/${PROJECT}-${TAG}-runtime.cdx.json"

# Additional image SBOM (jsbsim)
if [[ ! -f sbom-jsbsim.cdx.json && -f "sbom-jsbsim-${ARCH}.cdx.json" ]]; then
  cp -f "sbom-jsbsim-${ARCH}.cdx.json" sbom-jsbsim.cdx.json
fi
require_file sbom-jsbsim.cdx.json
cp sbom-jsbsim.cdx.json "${BUNDLE_DIR}/sboms/${PROJECT}-${TAG}-jsbsim.cdx.json"

if [[ "$VARIANT" == "devkit" ]]; then
  require_file sbom-builder.cdx.json
  cp sbom-builder.cdx.json "${BUNDLE_DIR}/sboms/${PROJECT}-${TAG}-builder.cdx.json"
fi

# ── Devkit extras ─────────────────────────────────────────────────────────────
if [[ "$VARIANT" == "devkit" ]]; then
  echo "Archiving source..."
  mkdir -p "${BUNDLE_DIR}/source"
  git archive --format=tar --prefix="${PROJECT}-${TAG}-src/" HEAD \
    | gzip -n > "${BUNDLE_DIR}/source/${PROJECT}-${TAG}-src.tar.gz"

  cp compose.dev.yaml "${BUNDLE_DIR}/compose.dev.yaml"
  set_compose_image "${BUNDLE_DIR}/compose.dev.yaml" "builder" "${BUILDER_IMAGE_REF}"
  cp compose.build.yaml "${BUNDLE_DIR}/compose.build.yaml"
fi

# ── Generate manifest.json ────────────────────────────────────────────────────
jq -n \
  --arg project "$PROJECT" \
  --arg tag "$TAG" \
  --arg arch "$ARCH" \
  --arg commit "$COMMIT" \
  --arg pipeline_url "$PIPELINE_URL" \
  --arg created_at "$CREATED_AT" \
  --arg variant "$VARIANT" \
  --arg registry "$REGISTRY" \
  --slurpfile ports ports.json \
  --slurpfile deps dependencies.json \
  '{
    project: $project,
    tag: $tag,
    arch: $arch,
    commit: $commit,
    pipeline_url: $pipeline_url,
    created_at: $created_at,
    variant: $variant,
    license: "Apache-2.0",
    images: [
      {
        name: $project,
        tag: $tag,
        registry: $registry,
        file: "images/\($project)-\($tag)-\($arch).tar"
      },
      {
        name: "\($project)-jsbsim",
        tag: $tag,
        registry: "\($registry)/jsbsim",
        file: "images/\($project)-jsbsim-\($tag)-\($arch).tar"
      }
    ],
    dependencies: $deps[0],
    ports: $ports[0]
  }' > "${BUNDLE_DIR}/manifest.json"

extract_rustdoc() {
  local container_id=""

  ensure_image "${BUILDER_IMAGE_REF}"
  if ! container_id=$(buildah from --arch="${ARCH}" "${BUILDER_IMAGE_REF}"); then
    echo "ERROR: failed to create extraction container from ${BUILDER_IMAGE_REF}" >&2
    exit 1
  fi

  mkdir -p "${BUNDLE_DIR}/docs/rustdoc"
  if ! buildah run "$container_id" -- tar cf - -C /build/target doc | tar xf - -C "${BUNDLE_DIR}/docs/rustdoc" --strip-components=1; then
    buildah rm "$container_id" >/dev/null 2>&1 || true
    echo "ERROR: failed to extract /build/target/doc from ${BUILDER_IMAGE_REF}" >&2
    exit 1
  fi

  buildah rm "$container_id" >/dev/null 2>&1 || true
}

echo "Extracting rustdoc..."
extract_rustdoc

# ── Extract native binaries into bundle ───────────────────────────────────────
echo "Extracting native binaries into ${BUNDLE_DIR}/bin..."
mkdir -p "${BUNDLE_DIR}/bin"
ensure_image "${BUILDER_IMAGE_REF}"
CTR=$(buildah from --arch="${ARCH}" "${BUILDER_IMAGE_REF}")
buildah run "$CTR" cat /build/target/release/${PROJECT} > "${BUNDLE_DIR}/bin/${PROJECT}"
buildah rm "$CTR"
chmod +x "${BUNDLE_DIR}/bin/${PROJECT}"

# ── Generate SHA256SUMS ──────────────────────────────────────────────────────
echo "Generating SHA256SUMS..."
(cd "$BUNDLE_DIR" && find . -type f ! -name SHA256SUMS ! -name manifest.json -print0 \
  | sort -z \
  | xargs -0 sha256sum > SHA256SUMS)

# ── Create final tar ─────────────────────────────────────────────────────────
echo "Creating ${OUTPUT}..."
tar czf "$OUTPUT" "$BUNDLE_DIR"
rm -rf "$BUNDLE_DIR"

echo "=== Done: ${OUTPUT} ==="
