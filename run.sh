#!/bin/sh
# Compila (se preciso) e abre o gerenciador. Uso: ./run.sh [PASTA]
# Sem PASTA, abre o HOME do usuário.
set -eu
if ! command -v cargo >/dev/null 2>&1; then
    echo "cargo não encontrado. Instale o Rust: https://rustup.rs" >&2
    exit 1
fi
project=$(dirname -- "$(readlink -f -- "$0")")
target=${CARGO_TARGET_DIR:-"$project/target"}
case $target in /*) ;; *) target=$PWD/$target ;; esac
# Sem `cd`: uma PASTA relativa vale a partir de onde o script foi chamado.
CARGO_TARGET_DIR=$target cargo build --release --locked --manifest-path "$project/Cargo.toml"
exec "$target/release/tatu" "$@"
