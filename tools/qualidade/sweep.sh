for f in wav/*.wav; do b=$(basename $f .wav)
./target/release/bench $f out/$b.def > out/$b.def.txt
./target/release/bench $f out/$b.full -100 100 100 > out/$b.full.txt
./target/release/bench $f out/$b.full24 -100 100 100 24 >/dev/null; done
