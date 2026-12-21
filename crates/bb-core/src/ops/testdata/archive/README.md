# Archive fixtures

Made with Info-ZIP `zip` 3.0 and GNU tar 1.35 from a small tree: `d/a.txt`
(`hello\n`, mode 0755), `d/sub/b.bin` (bytes `ff 00`) and the symlink `d/l`
pointing at `a.txt`, all with mtime 1700000000:

```sh
TZ=UTC zip -qry -X a.zip d
tar --format=gnu --owner=0 --group=0 --mtime=@1700000000 -cf a.tar d
```
