#!/usr/bin/env bash
# Every GPU check in one go. CI has no GPU, so run this by hand after changing how the
# model runs. It needs an NVIDIA GPU, the CUDA toolkit and the reference data: see
# docs/GPU.md.
set -euo pipefail
cd "$(dirname "$0")/.."

for data in results/raw/reference results/raw/reference-ablation; do
    if [ ! -d "$data" ]; then
        echo "error: $data is missing. Make it as described in tools/reference/README.md" >&2
        exit 1
    fi
done
export RAYON_NUM_THREADS="${RAYON_NUM_THREADS:-8}"

cargo clippy --workspace --all-targets --locked --features cuda -- -D warnings
cargo test --workspace --release --locked --features cuda
for check in compare_reference compare_ablation; do
    cargo run --release --locked -p phineas-core --features cuda --example "$check" -- --device cuda
done
echo "All GPU checks passed."
