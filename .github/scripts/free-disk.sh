#!/usr/bin/env bash
# Makes room for ./target on a Linux runner when the workspace disk has less than $1 GiB free.
#
# It prefers bind-mounting ./target from the runner's temporary disk, which is instant. Otherwise
# it deletes large preinstalled SDKs in the background so the job does not wait for the deletion.
# Run it after checkout, which would otherwise try to delete the mount.
set -euo pipefail

need=${1:?usage: free-disk.sh <GiB>}
workspace=${GITHUB_WORKSPACE:-$PWD}

available() {
  df -BG --output=avail "$1" | tail -1 | tr -dc '0-9'
}

df -h "$workspace" /mnt 2>/dev/null || true
if [ "$(available "$workspace")" -ge "$need" ]; then
  echo "The workspace disk has at least ${need}G free."
  exit 0
fi

if mountpoint -q /mnt && [ "$(available /mnt)" -ge "$need" ]; then
  sudo mkdir -p /mnt/target
  sudo chown "$(id -u):$(id -g)" /mnt/target
  mkdir -p "$workspace/target"
  sudo mount --bind /mnt/target "$workspace/target"
  echo "Mounted ./target from /mnt."
  exit 0
fi

echo "Deleting preinstalled SDKs in the background."
sudo nohup rm -rf /usr/share/dotnet /usr/local/lib/android /opt/ghc /opt/hostedtoolcache/CodeQL \
  >/dev/null 2>&1 &
