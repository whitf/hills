#!/usr/bin/env bash
# Rebuilds assets/models/*.glb from assets/src/*.py. Needs Blender: either
# `blender` on PATH or the Flatpak (org.blender.Blender).
#
#   assets/build.sh            # all models
#   assets/build.sh unit tower # just these
#   assets/build.sh sounds     # assets/sounds/*.wav (python3 with numpy, no Blender)
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if [ "${1:-}" = sounds ]; then
    exec python3 "$here/src/sounds.py"
fi
if command -v blender >/dev/null 2>&1; then
    blender=(blender)
else
    blender=(flatpak run org.blender.Blender)
fi
if [ "$#" -eq 0 ]; then
    set -- unit tree_a tree_b ruin_wall house tower
fi
for name in "$@"; do
    # Absolute path: the Flatpak starts in a different directory.
    "${blender[@]}" --background --python-exit-code 1 --python "$here/src/$name.py" \
        | grep -E "^wrote|Error|Traceback|^  File" || true
    test -s "$here/models/$name.glb" || { echo "failed to build $name" >&2; exit 1; }
done
