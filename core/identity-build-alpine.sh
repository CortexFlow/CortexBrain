#! /bin/bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

echo "Building cortexflow-identity image from core workspace context"
cd "$SCRIPT_DIR"

docker build -f src/components/identity/Dockerfile.alpine -t alpine-cf-identity:latest --provenance=false --sbom=false .
