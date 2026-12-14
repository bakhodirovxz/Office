#!/bin/sh
# M1: 10,000 fast-forward sessions per candidate (3 editors x 200 edits, 5-minute disconnect of one), seed 2026.
cd /e/office-target/phase-9/runs
for c in b a; do
  start=$(date +%s)
  ./p9-fuzz.exe fuzz $c 10000 2026 > fuzz10k-$c.txt 2>fuzz10k-$c.err
  echo "wall $(( $(date +%s) - start )) s" >> fuzz10k-$c.txt
done
