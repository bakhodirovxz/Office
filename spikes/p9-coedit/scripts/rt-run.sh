#!/bin/sh
# One real-time run: rt-run.sh <a|b> <minutes> <fixture text|table|comments> <port> <run tag> [offline_start_s offline_dur_s]
set -u
cand=$1; min=$2; fx=$3; port=$4; tag=$5; ofs=${6:-}; odur=${7:-}
cd /e/office-target/phase-9/rt
d=run-$tag-$cand; rm -rf $d; mkdir -p $d
./p9-rt.exe dumpbase $fx $d/base.json
./p9-server.exe $cand $d/base.json $port > $d/server.log 2>&1 &
srv=$!
sleep 2
for c in 0 1 2; do
  if [ $c = 2 ] && [ -n "$ofs" ]; then
    ./p9-rt.exe rt $cand ws://127.0.0.1:$port $c $min $((c+11)) $d/base.json $d/client$c.json $ofs $odur > $d/client$c.log 2>&1 &
  else
    ./p9-rt.exe rt $cand ws://127.0.0.1:$port $c $min $((c+11)) $d/base.json $d/client$c.json > $d/client$c.log 2>&1 &
  fi
done
wait $(jobs -p | grep -v "^$srv$") 2>/dev/null
# clients done: wait for the three outputs
while [ ! -f $d/client0.json ] || [ ! -f $d/client1.json ] || [ ! -f $d/client2.json ]; do sleep 2; done
curl -s http://127.0.0.1:$port/dump > $d/server.json
kill $srv
./p9-rt.exe rtcheck $d/server.json $d/client0.json $d/client1.json $d/client2.json | tee $d/check.txt
