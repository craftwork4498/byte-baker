# BSON reference checks

The vectors in `bson.rs` come from pymongo 4 (`bson.encode(json_util.loads(text)).hex()`
and `Decimal128(text).bid.hex()`), except the old types pymongo converts on
decoding (symbol, undefined, DBPointer), which come from the spec and the BSON
corpus.

`check_pymongo.py` checks both directions on 200 random documents of every
type: pymongo writes a stream of documents, and `bytebaker` must decode it to
the same relaxed Extended JSON; then `bytebaker` re-encodes it (through JSON
text) and pymongo must decode the result to the same documents.

```sh
python3 -m venv /tmp/bbref && /tmp/bbref/bin/pip install pymongo
T=$(mktemp -d)
/tmp/bbref/bin/python check_pymongo.py write $T/dump.bson $T/want.json
bytebaker run --json -e 'bson_decode(sequence=true)' $T/dump.bson > $T/got.json
python3 -c "import json; print(json.load(open('$T/got.json')) == json.load(open('$T/want.json')))"
bytebaker run -e 'bson_decode(sequence=true) | json_stringify | json_parse | bson_encode' \
    $T/dump.bson > $T/ours.bson
/tmp/bbref/bin/python check_pymongo.py read $T/ours.bson $T/want.json
```
