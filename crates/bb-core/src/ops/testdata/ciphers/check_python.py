# Reference check for the symmetric ciphers against Python's cryptography,
# pycryptodome and PyNaCl: random keys, IVs and lengths, both directions.
# Usage: python3 check_python.py path/to/bytebaker
#   (pip install cryptography pycryptodome pynacl)
import os, random, subprocess, sys, time, warnings
warnings.filterwarnings('ignore')
from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
from cryptography.hazmat.primitives import padding, keywrap
from cryptography.fernet import Fernet
from Crypto.Cipher import Blowfish, ARC4, Salsa20
from Crypto.Util import Counter
import nacl.secret
B = sys.argv[1]
random.seed(11)
def run(expr, data):
    p = subprocess.run([B, 'run', '-e', expr], input=data, capture_output=True)
    if p.returncode: raise RuntimeError(p.stderr.decode())
    return p.stdout
def run_hex(expr, data):
    return run(expr + ' | to_hex', data).decode().strip()
bad = n = 0
def check(what, got, want):
    global bad, n
    n += 1
    if got != want: bad += 1; print('FAIL', what, got[:80], want[:80])
def pkcs7(data, bits):
    p = padding.PKCS7(bits).padder(); return p.update(data) + p.finalize()
# AES and SM4 in every mode, against cryptography.
for name, alg, keylens in [('aes', algorithms.AES, [16, 24, 32]), ('sm4', algorithms.SM4, [16])]:
    for i in range(30):
        key, iv = os.urandom(random.choice(keylens)), os.urandom(16)
        mode = random.choice(['CBC', 'ECB', 'CTR', 'CFB', 'OFB'])
        data = os.urandom(random.randrange(0, 100))
        m = {'CBC': modes.CBC(iv), 'ECB': modes.ECB(), 'CTR': modes.CTR(iv), 'CFB': modes.CFB(iv), 'OFB': modes.OFB(iv)}[mode]
        e = Cipher(alg(key), m).encryptor()
        want = e.update(pkcs7(data, 128) if mode in ('CBC', 'ECB') else data) + e.finalize()
        args = f'key="{key.hex()}", mode="{mode}"' + ('' if mode == 'ECB' else f', iv="{iv.hex()}"')
        check(f'{name} {mode} encrypt', run_hex(f'{name}_encrypt({args})', data), want.hex())
        check(f'{name} {mode} decrypt', run(f'{name}_decrypt({args})', want), data)
# Blowfish, against pycryptodome (4- to 56-byte keys).
for i in range(30):
    key, iv = os.urandom(random.randrange(4, 57)), os.urandom(8)
    mode = random.choice(['CBC', 'ECB', 'CTR', 'CFB', 'OFB'])
    data = os.urandom(random.randrange(0, 100))
    if mode == 'CBC': c = Blowfish.new(key, Blowfish.MODE_CBC, iv=iv); want = c.encrypt(pkcs7(data, 64))
    elif mode == 'ECB': c = Blowfish.new(key, Blowfish.MODE_ECB); want = c.encrypt(pkcs7(data, 64))
    elif mode == 'CTR': c = Blowfish.new(key, Blowfish.MODE_CTR, counter=Counter.new(64, initial_value=int.from_bytes(iv, 'big'))); want = c.encrypt(data)
    elif mode == 'CFB': c = Blowfish.new(key, Blowfish.MODE_CFB, iv=iv, segment_size=64); want = c.encrypt(data)
    else: c = Blowfish.new(key, Blowfish.MODE_OFB, iv=iv); want = c.encrypt(data)
    args = f'key="{key.hex()}", mode="{mode}"' + ('' if mode == 'ECB' else f', iv="{iv.hex()}"')
    check(f'blowfish {mode} encrypt', run_hex(f'blowfish_encrypt({args})', data), want.hex())
    check(f'blowfish {mode} decrypt', run(f'blowfish_decrypt({args})', want), data)
# RC4 with drop, against pycryptodome.
for i in range(20):
    key, drop = os.urandom(random.randrange(1, 257)), random.choice([0, 0, 768, 3072, random.randrange(0, 5000)])
    data = os.urandom(random.randrange(0, 300))
    want = ARC4.new(key, drop=drop).encrypt(data)
    check('rc4', run_hex(f'rc4(key="{key.hex()}", key_format="hex", drop={drop})', data), want.hex())
# Salsa20 (16- and 32-byte keys, a starting counter) against pycryptodome;
# XSalsa20 against NaCl's secretbox, whose ciphertext after the 16-byte tag
# is the message XORed with the keystream from byte 32.
for i in range(20):
    key, nonce, ctr = os.urandom(random.choice([16, 32])), os.urandom(8), random.randrange(0, 1000)
    data = os.urandom(random.randrange(0, 300))
    c = Salsa20.new(key, nonce); c.encrypt(bytes(64 * ctr)); want = c.encrypt(data)
    check('salsa20', run_hex(f'salsa20(key="{key.hex()}", nonce="{nonce.hex()}", counter={ctr})', data), want.hex())
for i in range(10):
    key, nonce, data = os.urandom(32), os.urandom(24), os.urandom(random.randrange(1, 300))
    want = nacl.secret.SecretBox(key).encrypt(data, nonce).ciphertext[16:]
    got = run_hex(f'salsa20(key="{key.hex()}", nonce="{nonce.hex()}")', bytes(32) + data)[64:]
    check('xsalsa20', got, want.hex())
# AES key wrap, RFC 3394 and 5649, against cryptography.
for i in range(20):
    kek = os.urandom(random.choice([16, 24, 32]))
    if i % 2:
        key = os.urandom(8 * random.randrange(2, 8)); want, pad = keywrap.aes_key_wrap(kek, key), 'none'
    else:
        key = os.urandom(random.randrange(1, 70)); want, pad = keywrap.aes_key_wrap_with_padding(kek, key), 'rfc5649'
    args = f'key="{kek.hex()}", padding="{pad}"'
    check(f'kw {pad} wrap', run_hex(f'aes_key_wrap({args})', key), want.hex())
    check(f'kw {pad} unwrap', run(f'aes_key_unwrap({args})', want), key)
# Fernet: fixed IV and time against _encrypt_from_parts; random tokens both ways.
for i in range(10):
    key, iv, ts = Fernet.generate_key(), os.urandom(16), random.randrange(0, 2**33)
    data = os.urandom(random.randrange(0, 100))
    want = Fernet(key)._encrypt_from_parts(data, ts, iv)
    check('fernet fixed', run(f'fernet_encrypt(key="{key.decode()}", iv="{iv.hex()}", timestamp={ts})', data).strip(), want)
    token = run(f'fernet_encrypt(key="{key.decode()}")', data).strip()
    check('fernet ours->theirs', Fernet(key).decrypt(token, ttl=60), data)
    check('fernet theirs->ours', run(f'fernet_decrypt(key="{key.decode()}", ttl=60)', Fernet(key).encrypt(data)), data)
print(f'{n} checks, all match' if not bad else f'{bad} of {n} FAILED')
