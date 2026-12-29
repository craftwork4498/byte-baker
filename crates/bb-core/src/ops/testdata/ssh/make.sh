#!/bin/sh
# Throwaway SSH keys for ssh_key_parse, made with OpenSSH 10.2 (ssh-keygen).
# Run in this directory; expected.txt holds ssh-keygen's fingerprints.
set -e
rm -f id_* ca* known_hosts authorized_keys expected.txt
ssh-keygen -q -t ed25519 -N '' -C 'alice@example.com' -f id_ed25519
ssh-keygen -q -t rsa -b 2048 -N '' -C 'rsa key' -f id_rsa
for b in 256 384 521; do ssh-keygen -q -t ecdsa -b $b -N '' -C "ecdsa $b" -f id_ecdsa$b; done
ssh-keygen -q -t ed25519 -N 'correct horse' -C 'locked' -f id_locked
ssh-keygen -q -t ed25519 -N '' -C 'user ca' -f ca
ssh-keygen -q -s ca -I 'alice-laptop' -n alice,admin -V 20260101000000:20270101000000 -z 77 id_ed25519.pub
ssh-keygen -e -f id_rsa.pub > id_rsa.rfc4716
{
  echo "# A comment line"
  echo "from=\"10.0.0.0/8,192.168.1.*\",no-pty,command=\"echo 'hi, there'\" $(cat id_ed25519.pub)"
  echo "restrict $(cut -d' ' -f1,2 id_rsa.pub)"
  echo "cert-authority,principals=\"alice\" $(cat ca.pub)"
} > authorized_keys
{
  echo "github.com,140.82.121.4 $(cut -d' ' -f1,2 id_ecdsa256.pub)"
  echo "[git.example.com]:2222 $(cut -d' ' -f1,2 id_ed25519.pub)"
  echo "@cert-authority *.example.com $(cut -d' ' -f1,2 ca.pub)"
  echo "@revoked old.example.com $(cut -d' ' -f1,2 id_rsa.pub)"
} > known_hosts
ssh-keygen -q -H -f known_hosts && rm known_hosts.old
for f in id_ed25519.pub id_rsa.pub id_ecdsa256.pub id_ecdsa384.pub id_ecdsa521.pub id_ed25519-cert.pub ca.pub; do
  echo "$f $(ssh-keygen -l -E sha256 -f $f) | $(ssh-keygen -l -E md5 -f $f)" >> expected.txt
done
ssh-keygen -L -f id_ed25519-cert.pub | sed "s/ *$//" >> expected.txt
rm -f id_ed25519 id_rsa id_ecdsa256 id_ecdsa384 ca
