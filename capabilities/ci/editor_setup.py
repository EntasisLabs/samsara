"""Install portable Grapheme editor support without changing existing files."""

import argparse
import stat
import tomllib
from pathlib import Path

CI = Path(__file__).resolve().parent
SYNTAX = 'samsara-syntax.gr'


def setup(root, template):
    files = {
        SYNTAX: CI / 'syntax.gr',
        'grapheme.toml': CI / 'templates/rustci/grapheme.toml',
    }
    if template:
        files['ci.gr'] = CI / 'templates' / template / 'ci.gr'

    # Check every destination before creating anything. Never follow file links.
    pending = {}
    for name, source in files.items():
        path = root / name
        try:
            mode = path.lstat().st_mode
        except FileNotFoundError:
            pending[path] = source.read_bytes()
            continue
        if not stat.S_ISREG(mode):
            raise ValueError(f'{path}: expected a regular file; move the conflicting entry first')
        if name == 'ci.gr':
            continue  # User-authored workflows always win.
        if name == 'grapheme.toml':
            with path.open('rb') as stream:
                project = tomllib.load(stream).get('project')
            if not isinstance(project, dict) or project.get('syntax') != SYNTAX:
                raise ValueError(f'{path}: review existing settings and set syntax = "{SYNTAX}" '
                                 'under [project] manually, or use a separate workflow directory')
        elif path.read_bytes() != source.read_bytes():
            raise ValueError(f'{path}: differs from {source}; review and move it aside before retrying')

    root.mkdir(parents=True, exist_ok=True)
    for path, data in pending.items():
        with path.open('xb') as stream:
            stream.write(data)
        print(f'Created {path}')
    if not pending:
        print('Editor setup already present')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(prog='ci editor-setup', description=__doc__)
    parser.add_argument('directory', type=Path)
    parser.add_argument('--template', choices=['rustworkspace', 'rustci'],
                        help='also create ci.gr if absent')
    args = parser.parse_args()
    try:
        setup(args.directory, args.template)
    except (OSError, ValueError) as error:
        parser.exit(1, f'Editor setup failed for {args.directory}: {error}\n')
