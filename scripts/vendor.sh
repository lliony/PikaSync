#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
dest="${1:?请传入主应用根目录}/src-tauri/vendor/pikasync"
test -f "$1/src-tauri/src/lib.rs"
mkdir -p "$dest/src" "$dest/web"
cp crates/pikasync/src/*.rs "$dest/src/"
cp crates/pikasync/Cargo.toml "$dest/"
cp crates/pikasync/web/index.html "$dest/web/"
