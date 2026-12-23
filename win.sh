#!/bin/bash
# ./win.sh check | ./win.sh build
cd "$(dirname "$0")"; export RUSTC_BOOTSTRAP=1
cargo ${1:-check} ${2:-} -Zbuild-std=std,panic_abort --target x86_64-pc-windows-gnu
