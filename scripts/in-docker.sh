#!/usr/bin/env bash
# Fuehrt einen Befehl im offiziellen Anchor-Build-Image aus (kein lokales
# Solana/Anchor noetig). Beispiel: scripts/in-docker.sh anchor build
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
IMAGE="${ANCHOR_IMAGE:-solanafoundation/anchor:v1.0.2}"
docker run --rm \
  -v "$ROOT":/work -w /work \
  -v eid-onboarding-cargo:/root/.cargo/registry \
  "$IMAGE" bash -c "$(printf '%q ' "$@"); rc=\$?; chown -R $(id -u):$(id -g) /work; exit \$rc"
