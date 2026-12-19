# RSA and ECDSA test data

Throwaway keys and reference outputs for `ops/pubkey.rs`, made with OpenSSL 3.
The message is `byte baker` (no newline). The `.hex` files are `xxd -p` of the
binary output.

```sh
openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out rsa.pem
openssl pkey -in rsa.pem -traditional -out rsa.pkcs1.pem
openssl pkey -in rsa.pem -pubout -out rsa.pub.pem
openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out ec256.pem
openssl pkey -in ec256.pem -traditional -out ec256.sec1.pem
openssl pkey -in ec256.pem -pubout -out ec256.pub.pem
openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-384 -out ec384.pem
openssl pkey -in ec384.pem -pubout -out ec384.pub.pem

printf 'byte baker' > msg.txt
openssl dgst -sha256 -sign rsa.pem -out rsa-pkcs1-sha256.sig msg.txt
openssl dgst -sha512 -sign rsa.pem -sigopt rsa_padding_mode:pss -sigopt rsa_pss_saltlen:digest -out rsa-pss-sha512.sig msg.txt
openssl dgst -sha256 -sign ec256.pem -out ec256-sha256.der msg.txt
openssl dgst -sha384 -sign ec384.pem -out ec384-sha384.der msg.txt
openssl pkeyutl -encrypt -pubin -inkey rsa.pub.pem -pkeyopt rsa_padding_mode:oaep -pkeyopt rsa_oaep_md:sha256 -in msg.txt -out rsa-oaep-sha256.bin
openssl pkeyutl -encrypt -pubin -inkey rsa.pub.pem -pkeyopt rsa_padding_mode:pkcs1 -in msg.txt -out rsa-pkcs1.bin
openssl dgst -sha3-256 -sign rsa.pem -out rsa-pkcs1-sha3-256.sig msg.txt
openssl dgst -sha512-256 -sign rsa.pem -out rsa-pkcs1-sha512-256.sig msg.txt
openssl dgst -sha3-384 -sign ec384.pem -out ec384-sha3-384.der msg.txt
```
