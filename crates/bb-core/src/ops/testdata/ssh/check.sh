#!/bin/sh
# Compare ssh_key_parse's fingerprints with ssh-keygen's on fresh keys and
# certificates of every type. Usage: sh check.sh path/to/bytebaker
B=$1; T=$(mktemp -d); bad=0; n=0
ssh-keygen -q -t ed25519 -N '' -f $T/ca
for i in 1 2 3; do for t in ed25519 rsa ecdsa256 ecdsa384 ecdsa521; do
  case $t in ecdsa*) a="-t ecdsa -b ${t#ecdsa}";; rsa) a="-t rsa -b $((1024 + i * 1024))";; *) a="-t $t";; esac
  ssh-keygen -q $a -N '' -C "c $t $i" -f $T/k && ssh-keygen -q -s $T/ca -I id$i -n p$i -z $i $T/k.pub
  for f in $T/k.pub $T/k-cert.pub $T/k; do
    want=$(ssh-keygen -l -E sha256 -f $f | cut -d' ' -f2)
    got=$($B run -e 'ssh_key_parse | get("fingerprint")' < $f)
    n=$((n + 1)); [ "$got" = "$want" ] || { bad=$((bad + 1)); echo "FAIL $t $f $got $want"; }
  done
  rm -f $T/k $T/k.pub $T/k-cert.pub
done; done
rm -rf $T; [ $bad = 0 ] && echo "$n checks, all match" || echo "$bad of $n FAILED"
