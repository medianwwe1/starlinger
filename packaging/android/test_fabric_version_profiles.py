#!/usr/bin/env python3
"""Run the Fabric loader smoke test against each supported game-version profile."""

import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SMOKE = ROOT / "packaging" / "android" / "test_fabric_runtime.py"
VERSIONS = ("26.3", "1.21.1", "1.20.1")


def main():
    for version in VERSIONS:
        environment = os.environ.copy()
        environment["MEDIAN_FABRIC_GAME_VERSION"] = version
        print(f"=== Fabric runtime profile: Minecraft {version} ===", flush=True)
        subprocess.run([sys.executable, str(SMOKE)], check=True, env=environment)


if __name__ == "__main__":
    main()
