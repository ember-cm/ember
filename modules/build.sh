#!/bin/sh
set -eu
cd "$(dirname "$0")"
cargo build --locked --release --target wasm32-wasip2
for manifest in */module.yml; do
  package=$(dirname "$manifest")
  cp "target/wasm32-wasip2/release/$package.wasm" "$package/module.wasm.new"
  mv -f "$package/module.wasm.new" "$package/module.wasm"
  echo "built $package/module.wasm"
done
