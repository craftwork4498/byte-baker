# Compression fixtures

Each file holds `seq 1 300`, compressed by the reference tool:

```sh
seq 1 300 > nums.txt
bzip2 -c nums.txt > nums.bz2                 # bzip2 1.0.8
xz -c nums.txt > nums.xz                     # XZ Utils 5.8.2
xz --format=lzma -c nums.txt > nums.lzma
python3 -c "import lz4.frame, sys; sys.stdout.buffer.write(  # python-lz4 4.4
    lz4.frame.compress(open('nums.txt', 'rb').read(), content_checksum=True))" > nums.lz4
```

The other direction (these tools decompress what we write) was checked with
the same tools on empty, small and 3 MB inputs, and on concatenated streams.
