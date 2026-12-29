# Reference check for pbkdf2, scrypt and hkdf against Python's hashlib and cryptography.
# Usage: python3 check_python.py path/to/bytebaker   (pip install cryptography for HKDF)
import hashlib, os, random, subprocess, sys
B = sys.argv[1]
random.seed(5)
def run(expr, data):
    return subprocess.run([B, 'run', '-e', expr], input=data, capture_output=True, check=True).stdout.decode().strip()
names = {'sha1': 'sha1', 'sha224': 'sha224', 'sha256': 'sha256', 'sha384': 'sha384', 'sha512': 'sha512',
         'sha3-256': 'sha3_256', 'sha3-512': 'sha3_512', 'md5': 'md5', 'blake2b-512': 'blake2b', 'sha512-256': 'sha512_256'}
bad = 0
for i in range(60):
    pw = os.urandom(random.randrange(0, 80)); salt = os.urandom(random.randrange(0, 40))
    ours, py = random.choice(list(names.items()))
    it, ln = random.randrange(1, 3000), random.randrange(1, 150)
    got = run(f'pbkdf2(salt="{salt.hex()}", iterations={it}, hash="{ours}", length={ln})', pw)
    want = hashlib.pbkdf2_hmac(py, pw, salt, it, ln).hex()
    if got != want: bad += 1; print('pbkdf2', ours, it, ln, got, want)
for i in range(15):
    pw = os.urandom(random.randrange(0, 40)); salt = os.urandom(random.randrange(0, 40))
    n, r, p, ln = 2 ** random.randrange(1, 12), random.randrange(1, 9), random.randrange(1, 4), random.randrange(1, 100)
    got = run(f'scrypt(salt="{salt.hex()}", n={n}, r={r}, p={p}, length={ln})', pw)
    want = hashlib.scrypt(pw, salt=salt, n=n, r=r, p=p, dklen=ln).hex()
    if got != want: bad += 1; print('scrypt', n, r, p, got, want)
try:
    from cryptography.hazmat.primitives.kdf.hkdf import HKDF
    from cryptography.hazmat.primitives import hashes
    algs = {'sha256': hashes.SHA256, 'sha512': hashes.SHA512, 'sha1': hashes.SHA1, 'sha3-256': hashes.SHA3_256}
    for i in range(40):
        ikm = os.urandom(random.randrange(1, 64)); salt = os.urandom(random.randrange(0, 40)); info = os.urandom(random.randrange(0, 30))
        ours = random.choice(list(algs)); ln = random.randrange(1, 255 * 20)
        got = run(f'hkdf(salt="{salt.hex()}", info="{info.hex()}", info_format="hex", hash="{ours}", length={ln})', ikm)
        want = HKDF(algorithm=algs[ours](), length=ln, salt=salt or None, info=info).derive(ikm).hex()
        if got != want: bad += 1; print('hkdf', ours, ln)
    print('hkdf checked against cryptography')
except ImportError:
    print('cryptography not installed: hkdf checked against RFC 5869 only')
print('all match' if not bad else f'{bad} FAILED')
