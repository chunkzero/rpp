#!/usr/bin/env bash
# Keeps the v8 crate's prebuilt files across Cargo caches.
#
# The v8 build script stores its library in a gn_out directory beside Cargo's own
# files. rust-cache deletes that directory without invalidating the build script, so recompiling
# v8 from a warm cache fails. `save` copies gn_out into a directory that is cached separately and
# `restore` puts it back.
set -euo pipefail

usage="usage: v8-archive.sh <save|restore> <target profile directory>"
command=${1:?$usage}
profile_dir=${2:?$usage}

cargo_home=${CARGO_HOME:-$HOME/.cargo}
if command -v cygpath >/dev/null; then
  cargo_home=$(cygpath -u "$cargo_home")
fi
saved=$cargo_home/.rusty_v8/saved

case $command in
  save)
    # Its place in the profile directory depends on Cargo's build directory layout.
    gn_out=$(find "$profile_dir" -maxdepth 2 -type d -name gn_out -print -quit)
    if [ -z "$gn_out" ]; then
      echo "No prebuilt V8 files to save."
      exit 0
    fi
    rm -rf "$saved"
    mkdir -p "$saved"
    cp -a "$gn_out" "$saved/gn_out"
    dirname "${gn_out#"$profile_dir"/}" > "$saved/parent"
    echo "Saved $gn_out"
    ;;
  restore)
    if [ -d "$saved/gn_out" ]; then
      parent=$profile_dir/$(cat "$saved/parent")
      mkdir -p "$parent"
      rm -rf "$parent/gn_out"
      mv "$saved/gn_out" "$parent/gn_out"
      echo "Restored $parent/gn_out"
    else
      echo "No saved V8 files; the v8 build script downloads them."
      rm -rf "$profile_dir"/build/v8 "$profile_dir"/build/v8-* "$profile_dir"/.fingerprint/v8-*
    fi
    ;;
  *)
    echo "$usage" >&2
    exit 1
    ;;
esac
