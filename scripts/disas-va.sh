#!/usr/bin/env bash
# Disassemble a function in the on-disk decrypted eldenring.exe by virtual address.
# Usage: disas-va.sh <VA hex, e.g. 0x14074ae20 (2.7.2.0)> [num_bytes_dec, default 256]
# The exe is not a flat image, so the VA is mapped through the exe's own section table
# (`scripts/pe_image.py --adjust-vma`, shared with dump-data-va.sh). For `.text` on 2.7.2.0 that
# gives VA = file_offset + 0x140000a00, the delta this script used to hard-code.
# ER_EXE overrides the exe path; the default is the current user's native Steam install.
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
EXE="${ER_EXE:-$HOME/.local/share/Steam/steamapps/common/ELDEN RING/Game/eldenring.exe}"
VA="$1"
NB="${2:-256}"
va_dec=$((VA))
BASE_DELTA=$(python3 "$SCRIPT_DIR/pe_image.py" --adjust-vma "$va_dec" "$EXE")
objdump -D -b binary -m i386:x86-64 -M intel \
  --adjust-vma="$BASE_DELTA" \
  --start-address=$((va_dec)) \
  --stop-address=$((va_dec + NB)) \
  "$EXE" | grep -E '^\s+[0-9a-f]+:'
