#!/usr/bin/env bash
set -euo pipefail
export PATH="$HOME/.cargo/bin:$PATH"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OUT_DIR="${SCRIPT_DIR}/bin"
mkdir -p "$OUT_DIR"

CRATES=(
  adv-oob-mem
  adv-inf-loop
  adv-deep-rec
  adv-div-zero
  adv-bad-hostcall
)

WASM_FLAGS="-C link-arg=--stack-first -C link-arg=-zstack-size=8192 -C link-arg=--max-memory=65536"

for c in "${CRATES[@]}"; do
  echo "[build] Compiling ${c} -> wasm32-unknown-unknown (release)..."
  (cd "${SCRIPT_DIR}/${c}" && RUSTFLAGS="$WASM_FLAGS" cargo build --release --target wasm32-unknown-unknown)
  wasm_name="${c//-/_}.wasm"
  cp "${SCRIPT_DIR}/${c}/target/wasm32-unknown-unknown/release/${wasm_name}" "${OUT_DIR}/${c}.mapp"
  ls -lh "${OUT_DIR}/${c}.mapp"
done

echo "[build] Compiling moly-50hz-node -> wasm32-unknown-unknown (release)..."
NODE_DIR="${SCRIPT_DIR}/../compare_esp32c3/moly-50hz-node"
(cd "${NODE_DIR}" && RUSTFLAGS="$WASM_FLAGS" cargo build --release --target wasm32-unknown-unknown)
cp "${NODE_DIR}/target/wasm32-unknown-unknown/release/moly_50hz_node.wasm" "${OUT_DIR}/moly-50hz-node.mapp"
ls -lh "${OUT_DIR}/moly-50hz-node.mapp"
