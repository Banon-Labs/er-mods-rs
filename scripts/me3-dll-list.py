#!/usr/bin/env python3
"""Command line of `scripts/me3_dll_list.py`: which cdylibs this workspace ships.

Shells, CI workflows and `subprocess` callers run this file; Python callers import
`me3_dll_list` instead. The modes and the list's source are documented there.
"""

from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from me3_dll_list import main  # noqa: E402

if __name__ == "__main__":
    sys.exit(main())
