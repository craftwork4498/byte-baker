# Benchmarks against CyberChef

The same jobs done four ways: as a shell pipeline, with `bytebaker run`, in
Byte Baker's web app and in [CyberChef](https://gchq.github.io/CyberChef/).
Both web apps run in the same headless browser, driven by Playwright, with
the data file chosen with each app's Open file button. Every variant must give
the shell pipeline's output (trailing newlines aside), or the run fails.

The tasks are the `.bbk` files in
[`bench/browser/tasks`](https://github.com/craftwork4498/byte-baker/tree/main/bench/browser/tasks);
each one's header gives its shell pipeline and CyberChef recipe. Run them
with `mise run bench:browser`, and regenerate this page with
`mise run bench:browser:docs` (see `bench/browser/bench.mjs` for the
details and settings). For `bytebaker run` on bigger inputs and on all
cores, see [Benchmarks](benchmarks.md).

Last run: 2026-12-30.

- Data: random.aes 16.0 MB, random.b64 21.6 MB, access.log 19.0 MB, access.log.gz 3.4 MB, random.bin 16.0 MB; 5 runs per variant
- Machine: 12 CPUs, AMD Ryzen 5 7640U w/ Radeon 760M Graphics, linux
- bytebaker 0.4.0; CyberChef v11.7.0; chromium 161.0.8219.4 (Playwright, headless)

Mean wall-clock time. Web times run from choosing the file to the result being ready;
in brackets is each app's own timer, which counts only the run. The last column compares
the two web apps.

| task | input | output | shell | bytebaker CLI | bytebaker web | CyberChef | web vs CyberChef |
|------|-----:|-----:|-----:|-----:|-----:|-----:|-----:|
| aes-decrypt | 16.0 MB | 16.0 MB | 12 ms | 16 ms | 346 ms (186 ms) | 2.00 s (1.00 s) | 5.8× faster |
| base64-decode | 21.6 MB | 16.0 MB | 34 ms | 32 ms | 372 ms (212 ms) | 2.78 s (2.02 s) | 7.5× faster |
| extract-ips | 19.0 MB | 1.7 MB | 861 ms | 92 ms | 267 ms (111 ms) | 842 ms (123 ms) | 3.2× faster |
| grep-500 | 19.0 MB | 1.7 MB | 17 ms | 25 ms | 283 ms (125 ms) | 815 ms (96 ms) | 2.9× faster |
| gunzip | 3.4 MB | 19.0 MB | 30 ms | 37 ms | 220 ms (91 ms) | 815 ms (158 ms) | 3.7× faster |
| hex-encode | 16.0 MB | 32.0 MB | 147 ms | 27 ms | 300 ms (145 ms) | 2.22 s (1.24 s) | 7.4× faster |
| replace | 19.0 MB | 18.1 MB | 95 ms | 26 ms | 223 ms (66 ms) | 979 ms (257 ms) | 4.4× faster |
| sha256 | 16.0 MB | 0 KB | 11 ms | 13 ms | 603 ms (450 ms) | 1.51 s (537 ms) | 2.5× faster |
| unique-ips | 19.0 MB | 6 KB | 845 ms | 90 ms | 304 ms (147 ms) | 842 ms (119 ms) | 2.8× faster |
| upper | 19.0 MB | 19.0 MB | 13 ms | 13 ms | 196 ms (44 ms) | 863 ms (145 ms) | 4.4× faster |

Tasks:

- aes-decrypt: AES-256-CBC decryption with a known key and IV (openssl enc -K -iv). Shell: `openssl enc -d -aes-256-cbc -K 000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f -iv 0f0e0d0c0b0a09080706050403020100 -in random.aes`; CyberChef: `AES_Decrypt({'option':'Hex','string':'000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f'},{'option':'Hex','string':'0f0e0d0c0b0a09080706050403020100'},16,'CBC','Raw','Raw',{'option':'Hex','string':''},{'option':'Hex','string':''},'Off')`
- base64-decode: Decode wrapped base64 (as `base64` writes it) back to binary. Shell: `base64 -d random.b64`; CyberChef: `From_Base64('A-Za-z0-9+/=',true,false)`
- extract-ips: Every IPv4 address in the log, in order. Shell: `grep -oE '([0-9]{1,3}\.){3}[0-9]{1,3}' access.log`; CyberChef: `Extract_IP_addresses(true,false,false,false,false,false)`
- grep-500: Keep the log lines with status 500. Shell: `grep ' 500 ' access.log`; CyberChef: `Filter('Line feed',' 500 ',false)`
- gunzip: Decompress a gzipped log. Shell: `gunzip -c access.log.gz`; CyberChef: `Gunzip()`
- hex-encode: Binary to hex, no separators. Shell: `xxd -p random.bin | tr -d '\n'`; CyberChef: `To_Hex('None',0)`
- replace: Mask user names with a regex replacement. Shell: `sed -E 's/user[0-9]+/USER/g' access.log`; CyberChef: `Find_/_Replace({'option':'Regex','string':'user[0-9]+'},'USER',true,false,true,false)`
- sha256: SHA-256 of a binary file. Shell: `sha256sum random.bin | cut -d' ' -f1`; CyberChef: `SHA2('256',64,160)`
- unique-ips: The distinct IPv4 addresses in the log, sorted as text (CyberChef's own Shell: `grep -oE '([0-9]{1,3}\.){3}[0-9]{1,3}' access.log | LC_ALL=C sort -u`; CyberChef: `Extract_IP_addresses(true,false,false,false,false,true)Sort('Line feed',false,'Alphabetical (case sensitive)')`
- upper: Upper-case a whole web server log. Shell: `tr a-z A-Z < access.log`; CyberChef: `To_Upper_case('All')`
