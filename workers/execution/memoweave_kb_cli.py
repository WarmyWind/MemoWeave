"""Read-only CLI helper for querying MemoWeave's ephemeral loopback retrieval bridge."""
import argparse
import json
import os
import sys
import urllib.error
import urllib.request

_OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def _post(endpoint, payload):
    url = (os.environ.get('MEMOWEAVE_RETRIEVAL_URL') or '').strip().rstrip('/')
    token = (os.environ.get('MEMOWEAVE_RETRIEVAL_TOKEN') or '').strip()
    if not url.startswith('http://127.0.0.1:') or not token:
        return {'error': 'retrieval_bridge_unconfigured'}, 1
    body = json.dumps(payload, ensure_ascii=False).encode('utf8')
    req = urllib.request.Request(
        url + endpoint,
        data=body,
        headers={'Content-Type': 'application/json', 'X-MemoWeave-Token': token},
        method='POST',
    )
    try:
        with _OPENER.open(req, timeout=8.0) as resp:
            return json.loads(resp.read(65536).decode('utf8', errors='replace')), 0
    except urllib.error.HTTPError as exc:
        raw = exc.read(4096).decode('utf8', errors='replace')
        try:
            return json.loads(raw), 1
        except ValueError:
            return {'error': f'http_{exc.code}'}, 1
    except (OSError, ValueError):
        return {'error': 'bridge_unreachable'}, 1


def main(argv=None):
    parser = argparse.ArgumentParser(description='Read-only MemoWeave retrieval CLI')
    sub = parser.add_subparsers(dest='cmd', required=True)
    p1 = sub.add_parser('search-memory')
    p1.add_argument('--query', required=True)
    p1.add_argument('--limit', type=int)
    p1.add_argument('--source-kind')
    p2 = sub.add_parser('query-kg')
    p2.add_argument('--query', required=True)
    p2.add_argument('--hops', type=int)
    p2.add_argument('--limit', type=int)
    p3 = sub.add_parser('filter-timeline')
    p3.add_argument('--date-from')
    p3.add_argument('--date-to')
    p3.add_argument('--query')
    p3.add_argument('--source-kind')
    p3.add_argument('--limit', type=int)
    p4 = sub.add_parser('get-source-slice')
    p4.add_argument('--source-id', required=True)
    p4.add_argument('--offset-chars', type=int)
    p4.add_argument('--max-chars', type=int)
    args = parser.parse_args(argv)
    mapping = {
        'search-memory': ('/v1/search_memory', ('query', 'limit', 'source_kind')),
        'query-kg': ('/v1/query_kg', ('query', 'hops', 'limit')),
        'filter-timeline': ('/v1/filter_timeline', ('date_from', 'date_to', 'query', 'source_kind', 'limit')),
        'get-source-slice': ('/v1/get_source_slice', ('source_id', 'offset_chars', 'max_chars')),
    }
    endpoint, keys = mapping[args.cmd]
    payload = {k: getattr(args, k) for k in keys if getattr(args, k, None) is not None}
    out, code = _post(endpoint, payload)
    print(json.dumps(out, ensure_ascii=False), flush=True)
    return code


if __name__ == '__main__':
    sys.stdout.reconfigure(encoding='utf8')
    raise SystemExit(main())
