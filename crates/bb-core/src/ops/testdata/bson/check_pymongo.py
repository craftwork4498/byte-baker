# Reference check for bson_decode and bson_encode; see README.md.
import bson, json, random, sys, datetime, uuid
from bson import json_util, ObjectId, Decimal128, Int64, Regex, Timestamp, Code, MinKey, MaxKey, Binary
random.seed(7)
def val(d=0):
    r = random.randrange(14 if d < 3 else 10)
    return [lambda: random.randint(-2**31, 2**31-1), lambda: Int64(random.randint(-2**63, 2**63-1)),
            lambda: random.random()*1e6, lambda: ''.join(random.choice('abcé€😀 \n"') for _ in range(random.randrange(8))),
            lambda: random.choice([True, False, None]), lambda: ObjectId(),
            lambda: datetime.datetime(random.randint(1970, 2100), 3, 4, 5, 6, 7, random.randrange(1000)*1000, tzinfo=datetime.timezone.utc),
            lambda: Binary(uuid.uuid4().bytes, 4), lambda: Decimal128(str(random.randint(-10**20, 10**20)) + 'E' + str(random.randint(-30, 30))),
            lambda: Timestamp(random.randrange(2**32), random.randrange(2**32)),
            lambda: {f'k{i}': val(d+1) for i in range(random.randrange(4))},
            lambda: [val(d+1) for _ in range(random.randrange(4))],
            lambda: Regex('^a.*b$', 'im'), lambda: Code('f()', {'x': 1})][r]()
docs = [{f'f{i}': val() for i in range(random.randrange(1, 6))} for _ in range(200)]
opts = json_util.JSONOptions(json_mode=json_util.JSONMode.RELAXED, tz_aware=True)
if sys.argv[1] == 'write':
    open(sys.argv[2], 'wb').write(b''.join(bson.encode(d) for d in docs))
    json.dump(json.loads(json_util.dumps(docs, json_options=opts)), open(sys.argv[3], 'w'), sort_keys=True)
else:  # read back what bytebaker encoded
    data = open(sys.argv[2], 'rb').read()
    back = bson.decode_all(data, codec_options=opts)
    print('pymongo decodes our encoding identically:', json.loads(json_util.dumps(back, json_options=opts)) == json.load(open(sys.argv[3])))
