#!/bin/sh
# M1 real-time: 3 runs x 10 minutes per candidate, client 2 offline for 5 minutes from 60 s (all six in parallel).
cd /e/office-target/phase-9/rt
i=0
for fx in text table comments; do
  i=$((i+1))
  ./rt-run.sh b 10 $fx $((8800+i)) r$i 60 300 > rt-b-r$i.txt 2>&1 &
  ./rt-run.sh a 10 $fx $((8810+i)) r$i 60 300 > rt-a-r$i.txt 2>&1 &
done
wait
