# Reference check for yaml_parse and yaml_format; see README.md.
import json, random, subprocess, sys, yaml
B = sys.argv[1]
random.seed(11)
tricky = ['yes', 'No', 'on', 'OFF', 'y', 'n', '~', 'null', 'True', '1_000', '0777', '0x1f', '1:30', '.5', '1e3', '-', '- a',
          '? q', 'a: b', 'a #c', '#c', 'x:', '[a]', '{a}', '&a', '*a', '!t', '|', '>', "'q'", '"q"', '%', '@', '`',
          ' lead', 'trail ', 'two\nlines', 'end\n', 'both\n\n', '\n start', 'tab\tin', 'bell\x07', 'é ü 日本', '😀', '',
          'a,b', 'key=value', '2001-12-14', '+1', '-.inf', '.NaN', '<<', '=', 'plain words', 'x\r\ny', 'a\\b', '1e3', '07778', '\u2028']
def val(d=0):
    r = random.randrange(10 if d < 4 else 6)
    if r == 0: return random.choice(tricky)
    if r == 1: return random.randint(-2**63, 2**63 - 1)
    if r == 2: return random.choice([0.5, -1.25, 1e20, 2.0, 1e-7, float('inf'), 3.14159])
    if r == 3: return random.choice([True, False, None])
    if r == 4: return ''.join(random.choice('ab :#-\n\'"é') for _ in range(random.randrange(6)))
    if r == 5: return random.choice(tricky) + str(random.randrange(10))
    if r in (6, 7): return {random.choice(tricky + ['k1', 'k2', 'k3']): val(d + 1) for _ in range(random.randrange(4))}
    return [val(d + 1) for _ in range(random.randrange(4))]
import re
CORE_12 = re.compile(r'(null|Null|NULL|~|true|True|TRUE|false|False|FALSE|[-+]?[0-9]+|0o[0-7]+|0x[0-9a-fA-F]+'
                     r'|[-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)([eE][-+]?[0-9]+)?|[-+]?\.(inf|Inf|INF)|\.(nan|NaN|NAN))')
def one_way(t):
    # Text to PyYAML (YAML 1.1) but not to the YAML 1.2 core schema, so PyYAML
    # may write it unquoted; or U+2028, which PyYAML reads as a line break.
    return '\u2028' in t or bool(CORE_12.fullmatch(t))
def strings(x):
    if isinstance(x, str): yield x
    elif isinstance(x, dict):
        for k, v in x.items(): yield k; yield from strings(v)
    elif isinstance(x, list):
        for v in x: yield from strings(v)
def norm(x):  # JSON can't hold inf; both sides go through bytebaker's JSON, which writes null
    return json.loads(json.dumps(x).replace('Infinity', 'null'))
def run(expr, data):
    p = subprocess.run([B, 'run', '--json', '-e', expr], input=data, capture_output=True)
    if p.returncode: raise SystemExit(f'bytebaker failed: {p.stderr.decode()}\n{data.decode()}')
    return json.loads(p.stdout)
fails = 0
parsed = 0
for n in range(300):
    data = {f'k{i}': val() for i in range(random.randrange(1, 5))}
    two_way = not any(one_way(t) for t in strings(data))
    parsed += two_way
    for flow in (False, True, None) if two_way else ():
        dumped = yaml.safe_dump(data, default_flow_style=flow, allow_unicode=random.random() < 0.5, sort_keys=False)
        got = run('yaml_parse', dumped.encode())
        if got != norm(data):
            fails += 1; print('PARSE MISMATCH\n', dumped, '\n', got, '\n', norm(data)); break
    ours = subprocess.run([B, 'run', '-e', 'json_parse | yaml_format'], input=json.dumps(norm(data)).encode(), capture_output=True, check=True).stdout.decode()
    # The CLI adds a newline after text output; YAML ignores it.
    back = yaml.safe_load(ours)
    if norm(back) != norm(data):
        fails += 1; print('FORMAT MISMATCH\n', ours, '\n', back, '\n', data)
    if fails: break
print(f'300 documents match PyYAML: all written by yaml_format, {parsed} parsed in 3 styles' if not fails else 'FAILED')
