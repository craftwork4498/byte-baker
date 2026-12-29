# Reference check for password_hash and password_verify, in both directions: Python's
# libraries make hashes that we verify, and we make hashes that they verify.
# Usage: python3 check_python.py path/to/bytebaker
#   (pip install passlib bcrypt argon2-cffi; Werkzeug and Django hashes are built by hand)
import base64, hashlib, random, subprocess, sys, warnings
warnings.filterwarnings('ignore')
import argon2, bcrypt
from passlib.hash import sha512_crypt, sha256_crypt, md5_crypt, apr_md5_crypt, pbkdf2_sha256, pbkdf2_sha512, scrypt as pl_scrypt
B = sys.argv[1]
random.seed(9)
def run(expr, pw):
    p = subprocess.run([B, 'run', '-e', expr], input=pw, capture_output=True)
    if p.returncode: raise SystemExit(p.stderr.decode())
    return p.stdout.decode().strip()
def ours_verify(pw, h):
    return run(f'password_verify(hash=r#"{h}"#)', pw) == 'true'
def rand_pw():
    return ''.join(random.choice('abcXYZ019 !$#é日😀') for _ in range(random.randrange(0, 90))).encode()
ph = argon2.PasswordHasher(time_cost=1, memory_cost=64, parallelism=2)
theirs = {  # they hash, we verify
    'argon2id': lambda pw: ph.hash(pw),
    'argon2i': lambda pw: argon2.PasswordHasher(time_cost=2, memory_cost=32, parallelism=1, type=argon2.Type.I).hash(pw),
    'bcrypt': lambda pw: bcrypt.hashpw(pw[:72], bcrypt.gensalt(4)).decode(),
    'sha512-crypt': lambda pw: sha512_crypt.using(rounds=random.choice([1000, 5000, 6000])).hash(pw),
    'sha256-crypt': lambda pw: sha256_crypt.using(rounds=random.choice([1000, 5000])).hash(pw),
    'md5-crypt': lambda pw: md5_crypt.hash(pw),
    'apr1': lambda pw: apr_md5_crypt.hash(pw),
    'pbkdf2-sha256': lambda pw: pbkdf2_sha256.using(rounds=1000).hash(pw),
    'pbkdf2-sha512': lambda pw: pbkdf2_sha512.using(rounds=1000).hash(pw),
    'scrypt (passlib)': lambda pw: pl_scrypt.using(rounds=4).hash(pw),
    'werkzeug pbkdf2': lambda pw: 'pbkdf2:sha256:1000$saltySALT$' + hashlib.pbkdf2_hmac('sha256', pw, b'saltySALT', 1000).hex(),
    'werkzeug scrypt': lambda pw: 'scrypt:16:8:1$saltySALT$' + hashlib.scrypt(pw, salt=b'saltySALT', n=16, r=8, p=1, dklen=64).hex(),
    'django pbkdf2': lambda pw: 'pbkdf2_sha256$1000$salty$' + base64.b64encode(hashlib.pbkdf2_hmac('sha256', pw, b'salty', 1000)).decode(),
}
ours = {  # we hash, they verify
    'argon2id': ('memory=64, iterations=1', lambda h, pw: ph.verify(h, pw)),
    'bcrypt': ('cost=4', lambda h, pw: bcrypt.checkpw(pw[:72], h.encode())),
    'sha512-crypt': ('', lambda h, pw: sha512_crypt.verify(pw, h)),
    'sha256-crypt': ('iterations=2000', lambda h, pw: sha256_crypt.verify(pw, h)),
    'md5-crypt': ('', lambda h, pw: md5_crypt.verify(pw, h)),
    'apr1': ('', lambda h, pw: apr_md5_crypt.verify(pw, h)),
    'pbkdf2-sha256': ('iterations=1000', lambda h, pw: pbkdf2_sha256.verify(pw, h)),
    'pbkdf2-sha512': ('iterations=1000', lambda h, pw: pbkdf2_sha512.verify(pw, h)),
    'scrypt': ('cost=4', lambda h, pw: pl_scrypt.verify(pw, h)),
}
bad = n = 0
for i in range(4):
    for name, make in theirs.items():
        pw = rand_pw()
        h = make(pw)
        ok = ours_verify(pw, h); wrong = ours_verify(b'x' + pw, h)  # prefix: bcrypt ignores bytes past 72
        n += 1
        if not ok or wrong: bad += 1; print('VERIFY FAIL', name, pw, h, ok, wrong)
    for name, (params, check) in ours.items():
        pw = rand_pw()
        h = run(f'password_hash(algorithm="{name}"' + (f', {params}' if params else '') + ')', pw)
        try: good = check(h, pw)
        except Exception as e: good = False; print(e)
        n += 1
        if not good: bad += 1; print('HASH FAIL', name, pw, h)
print(f'{n} checks, all match' if not bad else f'{bad} of {n} FAILED')
