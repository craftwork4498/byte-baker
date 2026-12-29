# Reference check for key_generate, public_key, to_jwk, from_jwk, jwk_thumbprint
# and ecdsa_signature_convert against Python's cryptography and jwcrypto.
# Usage: python3 check_python.py path/to/bytebaker   (a release build: RSA
# key generation is slow unoptimised)  (pip install cryptography jwcrypto)
import json, os, random, subprocess, sys
from cryptography import x509
from cryptography.hazmat.primitives import serialization as ser
from cryptography.hazmat.primitives.asymmetric import ec, rsa, utils
from jwcrypto import jwk
B = sys.argv[1]
TD = os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')
random.seed(3)
def run(expr, data=b''):
    p = subprocess.run([B, 'run', '-e', expr], input=data, capture_output=True)
    if p.returncode: raise RuntimeError(expr + ': ' + p.stderr.decode())
    return p.stdout
bad = n = 0
def check(what, got, want):
    global bad, n
    n += 1
    if got != want: bad += 1; print('FAIL', what, str(got)[:100], str(want)[:100])
spki = lambda k: k.public_bytes(ser.Encoding.DER, ser.PublicFormat.SubjectPublicKeyInfo)
def jwk_of(key_pem, private):
    j = jwk.JWK.from_pem(key_pem)
    d = json.loads(j.export(private_key=private) if private else j.export_public())
    d.pop('kid', None)
    return d
for t in ['p256', 'p384', 'rsa2048', 'p256', 'p384', 'rsa3072']:
    # Generated keys load in cryptography, and both halves match.
    pair = json.loads(run(f'key_generate(type="{t}")'))
    priv = ser.load_pem_private_key(pair['private'].encode(), None)
    pub = ser.load_pem_public_key(pair['public'].encode())
    check(f'{t} pair', spki(priv.public_key()), spki(pub))
    pem = pair['private'].encode()
    # public_key, to_jwk (private and public) and the thumbprint.
    check(f'{t} public_key', run('public_key(format="der")', pem), spki(priv.public_key()))
    check(f'{t} to_jwk', json.loads(run('to_jwk', pem)), jwk_of(pem, True))
    check(f'{t} to_jwk public', json.loads(run('to_jwk(public_only=true)', pem)), jwk_of(pem, False))
    check(f'{t} thumbprint', run('jwk_thumbprint', pem).decode().strip(), jwk.JWK.from_pem(pem).thumbprint())
    # from_jwk on jwcrypto's JWKs, private and public.
    j = jwk.JWK.from_pem(pem)
    back = ser.load_pem_private_key(run('from_jwk', j.export(private_key=True).encode()), None)
    check(f'{t} from_jwk private', back.private_numbers(), priv.private_numbers())
    check(f'{t} from_jwk public', ser.load_pem_public_key(run('from_jwk', j.export_public().encode())).public_numbers(), pub.public_numbers())
    # format=jwk from key_generate is the same JWK as to_jwk would give.
    pj = json.loads(run(f'key_generate(type="{t}", format="jwk")'))
    pk = ser.load_pem_private_key(run('from_jwk', json.dumps(pj['private']).encode()), None)
    check(f'{t} jwk pair', spki(pk.public_key()), run('from_jwk(format="der")', json.dumps(pj['public']).encode()))
# Certificates and requests (any key type) against cryptography.
for f in ['chain.pem', 'req.csr']:
    data = open(os.path.join(TD, f), 'rb').read()
    obj = x509.load_pem_x509_certificate(data) if f.endswith('pem') else x509.load_pem_x509_csr(data)
    check(f'public_key {f}', run('public_key(format="der")', data), spki(obj.public_key()))
for k in [ec.generate_private_key(ec.SECP521R1()), ec.generate_private_key(ec.SECP256K1())]:
    # Certificate keys we can't otherwise use still come out.
    import datetime
    name = x509.Name([x509.NameAttribute(x509.oid.NameOID.COMMON_NAME, 'x')])
    now = datetime.datetime(2026, 1, 1)
    cert = x509.CertificateBuilder().subject_name(name).issuer_name(name).public_key(k.public_key()).serial_number(1) \
        .not_valid_before(now).not_valid_after(now + datetime.timedelta(days=1)).sign(k, __import__('cryptography.hazmat.primitives.hashes', fromlist=['x']).SHA256())
    check('public_key ' + k.curve.name, run('public_key(format="der")', cert.public_bytes(ser.Encoding.PEM)), spki(k.public_key()))
# ECDSA signature forms against cryptography's DSS encoding, all sizes.
for i in range(60):
    size = random.choice([32, 48, 66])
    r, s = random.randrange(1, 256 ** size >> random.choice([0, 0, 8, 9])), random.randrange(1, 256 ** size >> random.choice([0, 0, 8]))
    der = utils.encode_dss_signature(r, s)
    raw = r.to_bytes(size, 'big') + s.to_bytes(size, 'big')
    check('der->raw', run(f'ecdsa_signature_convert(size={size})', der), raw)
    check('raw->der', run('ecdsa_signature_convert(to="der")', raw), der)
    m = json.loads(run(f'ecdsa_signature_convert(to="map", size={size})', der))
    check('map', (int(m['r'], 16), int(m['s'], 16)), (r, s))
print(f'{n} checks, all match' if not bad else f'{bad} of {n} FAILED')
