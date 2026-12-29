# Archive fixtures

Made with Info-ZIP `zip` 3.0 and GNU tar 1.35 from a small tree: `d/a.txt`
(`hello\n`, mode 0755), `d/sub/b.bin` (bytes `ff 00`) and the symlink `d/l`
pointing at `a.txt`, all with mtime 1700000000:

```sh
TZ=UTC zip -qry -X a.zip d
tar --format=gnu --owner=0 --group=0 --mtime=@1700000000 -cf a.tar d
```

`methods.zip`, `xz.zip` and `lzma7.zip` hold `seq 1 300` compressed with the
other zip methods: bzip2 (12) and LZMA (14, with an end marker) from
Python's `zipfile`, and xz (95) and LZMA without an end marker (so the size comes from the
directory) from 7-Zip:

```sh
seq 1 300 > nums.txt
python3 -c "
import zipfile
with zipfile.ZipFile('methods.zip', 'w') as z:
    for name, m in [('bzip2.txt', zipfile.ZIP_BZIP2), ('lzma.txt', zipfile.ZIP_LZMA)]:
        info = zipfile.ZipInfo(name, (2023, 11, 14, 22, 13, 20)); info.compress_type = m
        z.writestr(info, open('nums.txt', 'rb').read())
"
cp nums.txt xz.txt && 7z a -tzip -mm=xz -mtc=off xz.zip xz.txt
cp nums.txt lzma7.txt && 7z a -tzip -mm=LZMA:eos=off -mtc=off lzma7.zip lzma7.txt
```
