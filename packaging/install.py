#!/usr/bin/env python3
"""Assemble a movable, private prefix. Never merge into an existing tree."""
import argparse
import os
from pathlib import Path
import shutil
import sys

ROOT = Path(__file__).resolve().parents[1]


def install(binaries, prefix, with_mcp):
    share = Path('share/samsara')
    skill = Path('skills/samsara-ci')
    files = [(binaries / name, Path('bin') / name, True)
             for name in ('samsara', 'native')]
    files.append((ROOT / 'packaging/preflight.py', Path('bin/samsara-preflight'), True))
    for asset in (skill / 'SKILL.md', skill / 'scripts/summary.py', Path('LICENSE')):
        files.append((ROOT / asset, share / asset, False))
    if with_mcp:
        adapter = Path('mcp/samsara_mcp.py')
        files.append((ROOT / adapter, share / adapter, False))

    for source, _, executable in files:
        if source.is_symlink() or not source.is_file() or not source.stat().st_size:
            raise ValueError(f'need a nonempty regular file, not a link: {source}')
        if executable and not os.access(source, os.X_OK):
            raise ValueError(f'need an executable: {source}')

    # Reserve the whole namespace before copying. Never clean up an existing prefix.
    prefix.mkdir(mode=0o700)
    try:
        for source, relative, executable in files:
            dest = prefix / relative
            dest.parent.mkdir(parents=True, exist_ok=True)
            with source.open('rb') as src, dest.open('xb') as dst:
                shutil.copyfileobj(src, dst)
                os.fchmod(dst.fileno(), 0o700 if executable else 0o600)
    except BaseException:
        shutil.rmtree(prefix)
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bin-dir', required=True, type=Path, help='trusted matching samsara and native executables')
    parser.add_argument('--prefix', required=True, type=Path, help='new directory in an existing trusted parent')
    parser.add_argument('--with-mcp', action='store_true', help='also require and copy the Python adapter')
    args = parser.parse_args()
    os.umask(0o077)
    try:
        install(args.bin_dir, args.prefix, args.with_mcp)
    except (ValueError, OSError) as exc:
        sys.exit(f'install failed (use a fresh prefix): {exc}')
    print(f'Installed in {args.prefix.absolute()}; set private CI_STATE and run bin/samsara-preflight')


if __name__ == '__main__':
    main()
