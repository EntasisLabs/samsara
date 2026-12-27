"""Select diagnostic fields from one Samsara graph-status snapshot on stdin."""
import json
import sys


def summary(data):
    if 'version' in data:
        if data['version'] != 1 or data['ok'] is not True:
            raise ValueError
        data = data['data']
    submission = data['submission']
    history = []
    for item in data['progress']['history']:
        history.append({
            'job': item['attempt']['id'], 'attempt': item['attempt']['number'],
            'worker': item.get('worker'), 'state': item['state'],
            'steps': [{'check': s['check'], 'exit': s.get('exit')}
                      for s in item['steps']],
        })
    return dict(id=data['id'], repo=submission['repo'], commit=submission['commit'],
                state=data['state'], history=history)


if __name__ == '__main__':
    try:
        print(json.dumps(summary(json.load(sys.stdin))))
    except (KeyError, TypeError, ValueError, AttributeError, RecursionError):
        sys.exit('Expected a Samsara graph-status JSON snapshot')
