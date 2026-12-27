#!/usr/bin/env python3
"""Assemble a movable, private prefix. Never merge into an existing tree."""
import argparse
import gzip
import hashlib
import os
from pathlib import Path
import shutil
import sys
import tarfile
import tempfile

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


def release(binaries, output):
    """Only archive a fresh installer tree, never arbitrary installed state."""
    output.mkdir(mode=0o700)
    try:
        archive = output / 'samsara.tar.gz'
        with tempfile.TemporaryDirectory(dir=output) as stage:
            prefix = Path(stage) / 'samsara'
            install(binaries, prefix, True)
            with archive.open('xb') as raw, gzip.GzipFile(
                filename='', mode='wb', fileobj=raw, mtime=0, compresslevel=6
            ) as gz, tarfile.open(fileobj=gz, mode='w', format=tarfile.USTAR_FORMAT) as tar:
                # TarInfo defaults to epoch, uid/gid zero and empty owner names.
                for path in [prefix, *sorted(prefix.rglob('*'))]:
                    entry = tarfile.TarInfo(path.relative_to(stage).as_posix())
                    entry.mode = path.stat().st_mode & 0o700
                    if path.is_dir():
                        entry.type = tarfile.DIRTYPE
                        tar.addfile(entry)
                    else:
                        entry.size = path.stat().st_size
                        with path.open('rb') as src:
                            tar.addfile(entry, src)
        with archive.open('rb') as src:
            digest = hashlib.file_digest(src, 'sha256').hexdigest()
        with (output / 'SHA256SUMS').open('x', encoding='ascii') as sums:
            sums.write(f'{digest}  {archive.name}\n')
    except BaseException:
        shutil.rmtree(output)
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bin-dir', required=True, type=Path, help='trusted matching samsara and native executables')
    target = parser.add_mutually_exclusive_group(required=True)
    target.add_argument('--release-dir', type=Path, help='new directory for archive including MCP and SHA256SUMS')
    target.add_argument('--prefix', type=Path, help='new directory in an existing trusted parent')
    parser.add_argument('--with-mcp', action='store_true', help='also require and copy the Python adapter')
    args = parser.parse_args()
    os.umask(0o077)
    try:
        if args.release_dir:
            release(args.bin_dir, args.release_dir)
            print(f'Private archive and SHA256SUMS in {args.release_dir.absolute()}')
            return
        install(args.bin_dir, args.prefix, args.with_mcp)
    except (ValueError, OSError) as exc:
        sys.exit(f'install failed (use a fresh destination): {exc}')
    print(f'Installed in {args.prefix.absolute()}; set private CI_STATE and run bin/samsara-preflight')


if __name__ == '__main__':
    main()
