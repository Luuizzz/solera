#!/usr/bin/env bash
# Compila solera.exe en Ubuntu 24.04 con el paquete mingw-w64.
set -euo pipefail
cd "$(dirname "$0")"

# Quita del .exe las rutas de la máquina y la fecha, para poder repetir la compilación.
export RUSTFLAGS="--remap-path-prefix=$PWD=/solera --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo -Clink-arg=-Wl,--no-insert-timestamp"
cargo build --release --locked --target x86_64-pc-windows-gnu --target-dir target/win

mkdir -p target/salida
cp target/win/x86_64-pc-windows-gnu/release/solera.exe target/salida/
cd target/salida
sha256sum solera.exe | tee SHA256SUMS
