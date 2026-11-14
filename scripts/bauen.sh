#!/usr/bin/env bash
# Baut die Windows-Programme (x64) per Cross-Compile unter Linux nach dist/.
# Aufruf: bash scripts/bauen.sh [werkzeug ...]   (ohne Angabe: alle)
# Braucht rustup mit Ziel x86_64-pc-windows-gnu und gcc-mingw-w64-x86-64.
set -euo pipefail
cd "$(dirname "$0")/.."
TARGET=x86_64-pc-windows-gnu
declare -A EXE=( [speicher-analyse]=Speicher-Analyse [batch-umbenenner]=Batch-Umbenenner [laufwerks-info]=Laufwerks-Info )
tools=("$@"); [ ${#tools[@]} -gt 0 ] || tools=(speicher-analyse batch-umbenenner laufwerks-info)
mkdir -p dist
for t in "${tools[@]}"; do
  [ -n "${EXE[$t]:-}" ] || { echo "unbekanntes Werkzeug: $t" >&2; exit 1; }
  echo "== $t"
  (cd "$t" && cargo build --locked --release --target "$TARGET")
  # Tests laufen nur unter Windows; hier wenigstens mitbauen.
  (cd "$t" && cargo test --locked --no-run --target "$TARGET")
  cp "$t/target/$TARGET/release/$t.exe" "dist/${EXE[$t]}.exe"
done
(cd dist && sha256sum ./*.exe | sed 's# \./# #' > SHA256SUMS && cat SHA256SUMS)
