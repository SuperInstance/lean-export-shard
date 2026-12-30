#!/usr/bin/env bash
# Reproduce the curated acceptance evidence logs for lean-export-shard.
# Writes only inside this crate directory (logs/, target/). No rm -f, no clone.
set -euo pipefail
cd "$(dirname "$0")/.."
BASE="../../m4-scratch"
SIB="../lean-export-index/logs/export-head.idx"
mkdir -p logs
cargo test > logs/test-debug.log 2>&1
cargo test --release > logs/test-release.log 2>&1
cargo build --release >/dev/null 2>&1
BIN=./target/release/lean-export-shard
if [ -f "$BASE/export-head.ndjson" ]; then
  "$BIN" prefix-info "$BASE/export-head.ndjson" > logs/prefix-info-1MiB.txt
  "$BIN" plan "$BASE/export-head.ndjson" --out logs/evidence-out --max-decls 2000 > logs/plan-real-max2000.txt 2>&1
  "$BIN" plan "$BASE/export-head.ndjson" --max-decls 900 > logs/plan-real-max900.txt 2>&1
  "$BIN" validate logs/evidence-out/shard-0000.ndjson > logs/validate-shard0.txt 2>&1
  "$BIN" validate logs/evidence-out/shard-0001.ndjson > logs/validate-shard1.txt 2>&1
  "$BIN" manifest logs/evidence-out/manifest.json > logs/manifest-cli.txt 2>&1
  python3 scripts/graph_probe.py "$BASE/export-head.ndjson" > logs/graph-components.txt 2>&1
fi
if [ -f "$BASE/export-head-8MiB.ndjson" ]; then
  "$BIN" prefix-info "$BASE/export-head-8MiB.ndjson" > logs/prefix-info-8MiB.txt
fi
"$BIN" plan fixtures/synth-small.ndjson --out logs/synth-out --max-decls 3 > logs/plan-synth.txt 2>&1
"$BIN" validate logs/synth-out/shard-0000.ndjson > logs/validate-synth0.txt 2>&1
"$BIN" validate logs/synth-out/shard-0001.ndjson > logs/validate-synth1.txt 2>&1
set +e
"$BIN" validate fixtures/broken-forward.ndjson > logs/validate-broken-forward.txt 2>&1
FWD_EXIT=$?
"$BIN" validate fixtures/broken-dup-index.ndjson > logs/validate-broken-dup.txt 2>&1
DUP_EXIT=$?
set -e
echo "broken-forward exit=$FWD_EXIT (expect 1); broken-dup exit=$DUP_EXIT (expect 1)"
if [ -f "$SIB" ]; then
  "$BIN" plan "$SIB" --max-decls 2000 > logs/plan-index-only.txt 2>&1
fi
echo "acceptance logs regenerated in logs/"
