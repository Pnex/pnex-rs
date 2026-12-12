#!/usr/bin/env python3
"""Remove build units of target/ that cargo-sweep 0.8 does not see.

Cargo now keeps each unit in `<profile>/build/<package>/<hash>/{fingerprint,out}`;
cargo-sweep only reads the older layout. A unit is as old as the last read of its
fingerprint, which every build that reuses it does (relatime: precise to a day).

    clean_units.py --days 3       units no build has read for 3 days
    clean_units.py --max-gb 60    the oldest units until target/ fits
"""

import argparse
import fcntl
import os
import re
import shutil
import sys
import time
from pathlib import Path

UNIT = re.compile(r"^[0-9a-f]{16}$")


def units(target: Path):
    """Every unit of every profile, cross-compiled ones included."""
    for pattern in ("*/build/*/*", "*/*/build/*/*"):
        for unit in target.glob(pattern):
            if UNIT.match(unit.name) and (unit / "fingerprint").is_dir():
                yield unit


def last_used(unit: Path) -> float:
    stats = [f.stat() for f in (unit / "fingerprint").iterdir()]
    return max((max(s.st_atime, s.st_mtime) for s in stats), default=0.0)


def size(path: Path) -> int:
    """Disk use, a hard link counted once."""
    seen, total = set(), 0
    for root, _, files in os.walk(path):
        for name in files:
            s = os.lstat(os.path.join(root, name))
            if (s.st_dev, s.st_ino) not in seen:
                seen.add((s.st_dev, s.st_ino))
                total += s.st_blocks * 512
    return total


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", type=Path, default=Path("target"))
    parser.add_argument("--dry-run", action="store_true")
    rule = parser.add_mutually_exclusive_group(required=True)
    rule.add_argument("--days", type=float)
    rule.add_argument("--max-gb", type=float)
    args = parser.parse_args()

    # The lock of scripts/guarded.sh: never remove a unit a running build reads.
    lock = open(Path(os.environ.get("XDG_RUNTIME_DIR", "/tmp")) / "pnex-heavy-build.lock", "a")
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        print("clean: a heavy build is running, nothing removed; run it again after", file=sys.stderr)
        return 1

    by_age = sorted((last_used(u), u) for u in units(args.target))
    oldest_kept = time.time() - args.days * 86400 if args.days is not None else None
    excess = size(args.target) - args.max_gb * 1e9 if args.max_gb is not None else None
    count = freed = 0
    for used, unit in by_age:
        if (oldest_kept is not None and used >= oldest_kept) or (
            excess is not None and freed >= excess
        ):
            break
        freed += size(unit)
        count += 1
        if not args.dry_run:
            shutil.rmtree(unit)
    verb = "would remove" if args.dry_run else "removed"
    print(f"clean: {verb} {count} of {len(by_age)} build units, {freed / 1e9:.1f} GB")
    return 0


if __name__ == "__main__":
    sys.exit(main())
