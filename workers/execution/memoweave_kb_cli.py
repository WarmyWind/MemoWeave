"""Read-only CLI helper for querying MemoWeave's ephemeral loopback retrieval & control bridge."""
import argparse
import json
import os
import socket
import sys
import urllib.error
import urllib.parse
import urllib.request

_OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))
_MAX_RESPONSE_BYTES = 524288


def _is_valid_loopback_url(url):
    if not isinstance(url, str) or not url.startswith('http://127.0.0.1:'):
        return False
    try:
        parsed = urllib.parse.urlsplit(url)
        port = parsed.port
    except ValueError:
        return False
    return (
        parsed.scheme == 'http'
        and parsed.hostname == '127.0.0.1'
        and not (parsed.username or parsed.password or parsed.query or parsed.fragment)
        and isinstance(port, int)
        and 1 <= port <= 65535
    )


def _post(endpoint, payload, *, timeout=12.0):
    url = (os.environ.get('MEMOWEAVE_RETRIEVAL_URL') or '').strip().rstrip('/')
    token = (os.environ.get('MEMOWEAVE_RETRIEVAL_TOKEN') or '').strip()
    if not _is_valid_loopback_url(url) or not token:
        return {'error': 'retrieval_bridge_unconfigured'}, 1
    body = json.dumps(payload, ensure_ascii=False).encode('utf8')
    req = urllib.request.Request(
        url + endpoint,
        data=body,
        headers={
            'Content-Type': 'application/json',
            'Authorization': f'Bearer {token}',
            'X-MemoWeave-Token': token,
        },
        method='POST',
    )
    try:
        with _OPENER.open(req, timeout=timeout) as resp:
            return json.loads(resp.read(_MAX_RESPONSE_BYTES).decode('utf8', errors='replace')), 0
    except urllib.error.HTTPError as exc:
        raw = exc.read(4096).decode('utf8', errors='replace')
        try:
            return json.loads(raw), 1
        except ValueError:
            return {'error': f'http_{exc.code}'}, 1
    except (TimeoutError, socket.timeout):
        return {'error': 'bridge_timeout'}, 1
    except (OSError, ValueError) as exc:
        if isinstance(getattr(exc, 'reason', None), (TimeoutError, socket.timeout)):
            return {'error': 'bridge_timeout'}, 1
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
    p5 = sub.add_parser('node-neighborhood')
    p5.add_argument('--node-id')
    p5.add_argument('--query')
    p5.add_argument('--hops', type=int)
    p5.add_argument('--limit', type=int)
    p6 = sub.add_parser('open-commitments')
    p6.add_argument('--query')
    p6.add_argument('--project-id')
    p6.add_argument('--status', default='open')
    p6.add_argument('--limit', type=int)
    p7 = sub.add_parser('daily-digest')
    p7.add_argument('--date')
    p7.add_argument('--days', type=int)
    p7.add_argument('--limit', type=int)
    args = parser.parse_args(argv)
    if args.cmd in ('node-neighborhood', 'open-commitments', 'daily-digest'):
        action_map = {
            'node-neighborhood': ('get_node_neighborhood', ('node_id', 'query', 'hops', 'limit')),
            'open-commitments': ('list_open_commitments', ('query', 'project_id', 'status', 'limit')),
            'daily-digest': ('get_daily_digest', ('date', 'days', 'limit')),
        }
        action, keys = action_map[args.cmd]
        tool_args = {'action': action}
        for k in keys:
            val = getattr(args, k, None)
            if val is not None:
                tool_args[k] = val
        out, code = _post('/v1/tools/call', {'name': 'memoweave_kb_query', 'arguments': tool_args})
        print(json.dumps(out, ensure_ascii=False), flush=True)
        return code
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
