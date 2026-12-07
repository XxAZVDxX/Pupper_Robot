#!/usr/bin/env bash
#
# Double-click launcher for the Pupper Link exporter (macOS).
#
# Finder starts this in Terminal with the working directory set to your home
# folder, so the path is anchored to the script itself. All the work lives in
# export.sh, which is shared with Linux.

set -euo pipefail

cd "$(dirname "$0")"

exec bash ./export.sh
