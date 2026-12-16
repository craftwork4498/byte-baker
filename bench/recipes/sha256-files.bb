#!/usr/bin/env -S bb run
# Hash many files, like sha256sum.
# shell: sha256sum files/*
# input: files/*
sha256 | format("{}  {$file}")
