"""Pure-Python stdlib RFC 8032 Ed25519 signing & verification CLI for MemoWeave update manifests.

Zero third-party dependencies. Compatible verbatim with Rust `ed25519_dalek::VerifyingKey::verify_strict`
and `crates/app-runtime/src/app_updater.rs` canonical payload `"{version}\\n{sha256}\\n{url}"`.
"""

import argparse
import base64
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import sys

P = (1 << 255) - 19
L = (1 << 252) + 27742317777372353535851937790883648493
D = (-121665 * pow(121666, P - 2, P)) % P
I = pow(2, (P - 1) // 4, P)
IDENTITY = (0, 1, 1, 0)


def _recover_x(y: int, sign: int) -> int:
    if y >= P:
        raise ValueError('non-canonical y')
    y2 = (y * y) % P
    u = (y2 - 1) % P
    v = (D * y2 + 1) % P
    x2 = (u * pow(v, P - 2, P)) % P
    if x2 == 0:
        if sign:
            raise ValueError('non-canonical zero x')
        return 0
    x = pow(x2, (P + 3) // 8, P)
    if (x * x - x2) % P != 0:
        x = (x * I) % P
        if (x * x - x2) % P != 0:
            raise ValueError('point not on curve')
    if (x & 1) != sign:
        x = P - x
    return x


_BY = (4 * pow(5, P - 2, P)) % P
_BX = _recover_x(_BY, 0)
BASE = (_BX, _BY, 1, (_BX * _BY) % P)


def _point_add(p1: tuple[int, int, int, int], p2: tuple[int, int, int, int]) -> tuple[int, int, int, int]:
    x1, y1, z1, t1 = p1
    x2, y2, z2, t2 = p2
    a = ((y1 - x1) * (y2 - x2)) % P
    b = ((y1 + x1) * (y2 + x2)) % P
    c = (t1 * 2 * D * t2) % P
    d = (z1 * 2 * z2) % P
    e = (b - a) % P
    f = (d - c) % P
    g = (d + c) % P
    h = (b + a) % P
    return ((e * f) % P, (g * h) % P, (f * g) % P, (e * h) % P)


def _scalar_mult(s: int, pt: tuple[int, int, int, int]) -> tuple[int, int, int, int]:
    res = IDENTITY
    cur = pt
    while s > 0:
        if s & 1:
            res = _point_add(res, cur)
        cur = _point_add(cur, cur)
        s >>= 1
    return res


def _encode_point(pt: tuple[int, int, int, int]) -> bytes:
    x, y, z, _ = pt
    zi = pow(z, P - 2, P)
    x = (x * zi) % P
    y = (y * zi) % P
    enc = bytearray(y.to_bytes(32, 'little'))
    if x & 1:
        enc[31] |= 0x80
    return bytes(enc)


def _decode_point(raw: bytes) -> tuple[int, int, int, int]:
    if len(raw) != 32:
        raise ValueError('invalid point length')
    sign = (raw[31] >> 7) & 1
    y_bytes = bytearray(raw)
    y_bytes[31] &= 0x7F
    y = int.from_bytes(y_bytes, 'little')
    x = _recover_x(y, sign)
    return (x, y, 1, (x * y) % P)


def _point_equal(p1: tuple[int, int, int, int], p2: tuple[int, int, int, int]) -> bool:
    x1, y1, z1, _ = p1
    x2, y2, z2, _ = p2
    return (x1 * z2 - x2 * z1) % P == 0 and (y1 * z2 - y2 * z1) % P == 0


def _clamp_scalar(seed_hash_low: bytes) -> int:
    a = bytearray(seed_hash_low)
    a[0] &= 248
    a[31] &= 127
    a[31] |= 64
    return int.from_bytes(a, 'little')


def ed25519_public_key(seed: bytes) -> bytes:
    if len(seed) != 32:
        raise ValueError('Ed25519 private seed must be exactly 32 bytes')
    h = hashlib.sha512(seed).digest()
    a = _clamp_scalar(h[:32])
    return _encode_point(_scalar_mult(a, BASE))


def ed25519_sign(seed: bytes, message: bytes) -> bytes:
    if len(seed) != 32:
        raise ValueError('Ed25519 private seed must be exactly 32 bytes')
    h = hashlib.sha512(seed).digest()
    a = _clamp_scalar(h[:32])
    prefix = h[32:]
    pk = _encode_point(_scalar_mult(a, BASE))
    r = int.from_bytes(hashlib.sha512(prefix + message).digest(), 'little') % L
    r_enc = _encode_point(_scalar_mult(r, BASE))
    k = int.from_bytes(hashlib.sha512(r_enc + pk + message).digest(), 'little') % L
    s = (r + k * a) % L
    return r_enc + s.to_bytes(32, 'little')


def ed25519_verify(public_key: bytes, message: bytes, signature: bytes) -> bool:
    if len(public_key) != 32 or len(signature) != 64:
        return False
    try:
        a_pt = _decode_point(public_key)
        r_pt = _decode_point(signature[:32])
    except ValueError:
        return False
    if _point_equal(_scalar_mult(8, a_pt), IDENTITY) or _point_equal(_scalar_mult(8, r_pt), IDENTITY):
        return False
    s = int.from_bytes(signature[32:], 'little')
    if s >= L:
        return False
    k = int.from_bytes(hashlib.sha512(signature[:32] + public_key + message).digest(), 'little') % L
    lhs = _scalar_mult(s, BASE)
    rhs = _point_add(r_pt, _scalar_mult(k, a_pt))
    return _point_equal(lhs, rhs)


def canonical_manifest_payload(version: str, sha256: str, url: str) -> bytes:
    return f'{version.strip()}\n{sha256.strip()}\n{url.strip()}'.encode('utf-8')


def decode_fixed_bytes(raw: str, expected_len: int) -> bytes:
    s = raw.strip()
    if len(s) == expected_len * 2:
        try:
            b = bytes.fromhex(s)
            if len(b) == expected_len:
                return b
        except ValueError:
            pass
    b = base64.b64decode(s, validate=True)
    if len(b) != expected_len:
        raise ValueError(f'expected {expected_len} bytes, got {len(b)}')
    return b


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open('rb') as fh:
        while chunk := fh.read(1024 * 1024):
            h.update(chunk)
    return h.hexdigest()


def _cmd_keygen(args: argparse.Namespace) -> int:
    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    priv_path = out_dir / 'ed25519-private.b64'
    pub_path = out_dir / 'ed25519-public.b64'
    if not args.force and (priv_path.exists() or pub_path.exists()):
        print('Refusing to overwrite existing key files without --force.', file=sys.stderr)
        return 1
    seed = os.urandom(32)
    pub = ed25519_public_key(seed)
    priv_path.write_text(base64.b64encode(seed).decode('ascii') + '\n', encoding='utf-8')
    pub_b64 = base64.b64encode(pub).decode('ascii')
    pub_path.write_text(pub_b64 + '\n', encoding='utf-8')
    print(json.dumps({
        'private_key_path': str(priv_path),
        'public_key_path': str(pub_path),
        'public_key_b64': pub_b64,
    }, ensure_ascii=False))
    return 0


def _cmd_sign(args: argparse.Namespace) -> int:
    priv_text = Path(args.private_key).read_text(encoding='utf-8-sig')
    seed = decode_fixed_bytes(priv_text, 32)
    installer = Path(args.installer)
    if not installer.is_file():
        print(f'Installer not found: {installer}', file=sys.stderr)
        return 1
    digest = sha256_file(installer)
    version = args.version.strip()
    url = args.url.strip()
    sig = ed25519_sign(seed, canonical_manifest_payload(version, digest, url))
    sig_b64 = base64.b64encode(sig).decode('ascii')
    pub_date = args.pub_date or datetime.now(timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ')
    manifest = {
        'version': version,
        'notes': args.notes,
        'pub_date': pub_date,
        'url': url,
        'sha256': digest,
        'signature': sig_b64,
        'platforms': {
            'windows-x86_64': {
                'url': url,
                'sha256': digest,
                'signature': sig_b64,
            },
        },
    }
    out_path = Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
    print(json.dumps({'manifest': str(out_path), 'version': version, 'sha256': digest}, ensure_ascii=False))
    return 0


def _cmd_verify(args: argparse.Namespace) -> int:
    pk_arg = args.public_key.strip()
    pk_path = Path(pk_arg)
    pk_raw = pk_path.read_text(encoding='utf-8-sig') if pk_path.is_file() else pk_arg
    try:
        pub = decode_fixed_bytes(pk_raw, 32)
        manifest = json.loads(Path(args.manifest).read_text(encoding='utf-8-sig'))
    except Exception as exc:
        print(f'INVALID: {exc}', file=sys.stderr)
        return 1
    version = str(manifest.get('version') or '').strip()
    plat = (manifest.get('platforms') or {}).get('windows-x86_64') or {}
    url = str(manifest.get('url') or plat.get('url') or '').strip()
    sha = str(manifest.get('sha256') or plat.get('sha256') or '').strip()
    sig_str = str(manifest.get('signature') or plat.get('signature') or '').strip()
    if plat:
        if plat.get('url') and str(plat['url']).strip() != url:
            print('INVALID: platforms.windows-x86_64.url mismatch', file=sys.stderr)
            return 1
        if plat.get('sha256') and str(plat['sha256']).strip() != sha:
            print('INVALID: platforms.windows-x86_64.sha256 mismatch', file=sys.stderr)
            return 1
        if plat.get('signature') and str(plat['signature']).strip() != sig_str:
            print('INVALID: platforms.windows-x86_64.signature mismatch', file=sys.stderr)
            return 1
    if not version or not url or not sha or not sig_str:
        print('INVALID: missing version/url/sha256/signature fields', file=sys.stderr)
        return 1
    try:
        sig = decode_fixed_bytes(sig_str, 64)
    except ValueError as exc:
        print(f'INVALID signature encoding: {exc}', file=sys.stderr)
        return 1
    if not ed25519_verify(pub, canonical_manifest_payload(version, sha, url), sig):
        print('INVALID: Ed25519 signature verification failed', file=sys.stderr)
        return 1
    print(f'VALID: version={version} sha256={sha}')
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='cmd', required=True)

    p_gen = sub.add_parser('keygen', help='Generate Ed25519 signing keypair')
    p_gen.add_argument('--out-dir', required=True)
    p_gen.add_argument('--force', action='store_true')

    p_sign = sub.add_parser('sign', help='Sign an update manifest for an installer')
    p_sign.add_argument('--private-key', required=True)
    p_sign.add_argument('--version', required=True)
    p_sign.add_argument('--installer', required=True)
    p_sign.add_argument('--url', required=True)
    p_sign.add_argument('--notes', default='')
    p_sign.add_argument('--pub-date', default=None)
    p_sign.add_argument('--out', required=True)

    p_ver = sub.add_parser('verify', help='Verify a signed update manifest')
    p_ver.add_argument('--public-key', required=True)
    p_ver.add_argument('--manifest', required=True)

    args = parser.parse_args(argv)
    if args.cmd == 'keygen':
        return _cmd_keygen(args)
    if args.cmd == 'sign':
        return _cmd_sign(args)
    return _cmd_verify(args)


if __name__ == '__main__':
    raise SystemExit(main())
