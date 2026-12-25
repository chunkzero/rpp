#!/usr/bin/env bash
# Restores the prebuilt V8 library after a Cargo cache restore.
#
# The v8 build script downloads the library into <profile>/gn_out, beside the build, deps and
# .fingerprint directories that rust-cache keeps. rust-cache deletes gn_out, so a warm build skips
# the build script and fails to link. Restoring the file keeps v8 and its dependents cached.
# Downloads go to $CARGO_HOME/.rusty_v8, where the build script also looks before downloading.
set -euo pipefail

profile_dir=${1:?usage: v8-archive.sh <target profile directory>}

shopt -s nullglob
outputs=("$profile_dir"/build/v8-*/output)
if [ ${#outputs[@]} -eq 0 ]; then
  echo "No cached v8 build; the build script downloads V8."
  exit 0
fi

mapfile -t urls < <(sed -n 's/^static lib URL: //p' "${outputs[@]}" | tr -d '\r' | sort -u)
if [ ${#urls[@]} -ne 1 ]; then
  echo "::warning::Found ${#urls[@]} cached V8 library URLs; rerunning the v8 build script."
  rm -rf "$profile_dir"/.fingerprint/v8-* "$profile_dir"/build/v8-*
  exit 0
fi
url=${urls[0]}

name=librusty_v8.a
if [ "${RUNNER_OS:-}" = Windows ]; then
  name=rusty_v8.lib
fi
lib=$profile_dir/gn_out/obj/$name
if [ -f "$lib" ]; then
  exit 0
fi

cargo_home=${CARGO_HOME:-$HOME/.cargo}
if command -v cygpath >/dev/null; then
  cargo_home=$(cygpath -u "$cargo_home")
fi
# The build script's cache name: the URL with every non-alphanumeric character replaced by _.
archive=$cargo_home/.rusty_v8/${url//[^a-zA-Z0-9]/_}
if [ ! -f "$archive" ]; then
  echo "Downloading $url"
  mkdir -p "${archive%/*}"
  curl -fsSL --retry 5 --retry-all-errors -o "$archive.tmp" "$url"
  mv "$archive.tmp" "$archive"
fi

mkdir -p "${lib%/*}"
gzip -dc "$archive" > "$lib"
# The build script skips its download when this file names the same URL.
printf '%s' "$url" > "${lib%.*}.sum"
echo "Restored $lib from $archive"
