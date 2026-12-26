#!/usr/bin/env python3
"""Read one graph-status per file, emit a local report or Medousa tool arguments."""
import argparse
import json
import sys

from status import load
from view import render


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--format', choices=['html', 'report', 'artifact'], default='html')
    parser.add_argument('files', nargs='+', help='snapshot path or - for stdin')
    args = parser.parse_args()
    try:
        runs = load(args.files)
        if args.format == 'report':
            return json.dumps(dict(schema='ci.graph-history/1', runs=runs))
        html = render(runs)
        if args.format == 'artifact':
            return json.dumps(dict(action='artifacts.write', intent='Inspect offline CI graph history',
                                   title='CI · Graph history', presentation='panel', height=760,
                                   content=html))
        return html
    except (ValueError, OSError, TypeError, LookupError, AttributeError, OverflowError, RecursionError):
        sys.exit('Cannot render: unreadable, invalid, duplicate or unsupported graph status.')


if __name__ == '__main__':
    print(main())
