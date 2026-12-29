# Reference check for mime_parse, mime_decode and mime_encode; see README.md.
import json, subprocess, sys, random, email, email.policy
from email.message import EmailMessage
from email.header import Header, decode_header, make_header
B = sys.argv[1]
random.seed(3)
words = ['café', 'naïve', 'Grüße', '日本語', 'emoji 🎉', 'plain', 'a=b?c', '€uro', 'x' * 90]
ok = True
for n in range(40):
    m = EmailMessage()
    subj = ' '.join(random.choice(words) for _ in range(random.randrange(1, 6)))
    m['Subject'] = subj
    m['From'] = 'René Ä <r@example.com>'
    m['To'] = 'b@example.com'
    body = '\n'.join(random.choice(words) for _ in range(random.randrange(1, 30))) + '\n'
    m.set_content(body, cte=random.choice(['quoted-printable', 'base64', '8bit']))
    if random.random() < 0.6:
        m.add_alternative('<p>' + body + '</p>\n', subtype='html')
    for _ in range(random.randrange(3)):
        data = bytes(random.randrange(256) for _ in range(random.randrange(200)))
        m.add_attachment(data, maintype='application', subtype='octet-stream', filename=random.choice(words) + '.bin')
    raw = m.as_bytes(policy=email.policy.SMTP)
    got = json.loads(subprocess.run([B, 'run', '--json', '-e', 'mime_parse(flat=true)'], input=raw, capture_output=True, check=True).stdout)
    top = json.loads(subprocess.run([B, 'run', '--json', '-e', 'mime_parse'], input=raw, capture_output=True, check=True).stdout)
    parsed = email.message_from_bytes(raw, policy=email.policy.default)
    want = []
    for part in parsed.walk():
        if part.is_multipart():
            continue
        ct = part.get_content_type()
        if ct.startswith('text/'):
            b = part.get_content()
        else:
            import base64
            p = part.get_payload(decode=True)
            try: b = p.decode()
            except UnicodeDecodeError: b = {'bytes': base64.b64encode(p).decode()}
        d = {'content_type': ct, 'body': b}
        if part.get_filename(): d['filename'] = part.get_filename()
        want.append(d)
    mine = [{k: p[k] for k in ('content_type', 'body', 'filename') if k in p} for p in got]
    # Python normalises text bodies to \n.
    for p in mine + want:
        if isinstance(p['body'], str) and p['content_type'].startswith('text/'):
            p['body'] = p['body'].replace('\r\n', '\n')
    if mine != want or top['headers']['subject'] != subj:
        ok = False
        print('MISMATCH', n, subj, '\n', mine, '\n', want, top['headers']['subject'])
        break
    # mime_encode: Python must decode ours; we must decode Python's Header.encode().
    enc = subprocess.run([B, 'run', '-e', 'mime_encode'], input=subj.encode(), capture_output=True, check=True).stdout.decode()
    if str(make_header(decode_header(enc))) != subj:
        ok = False; print('Python decodes our encoding differently', subj, enc); break
    penc = Header(subj, 'utf-8').encode()
    back = subprocess.run([B, 'run', '-e', 'mime_decode'], input=penc.encode(), capture_output=True, check=True).stdout.decode()
    if back.rstrip('\n') != subj:
        ok = False; print('we decode Python\'s encoding differently', repr(penc), repr(back)); break
print('all 40 messages match Python' if ok else 'FAILED')
