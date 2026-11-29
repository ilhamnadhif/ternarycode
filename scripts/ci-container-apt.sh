#!/usr/bin/env bash
# apt-get update and install inside an Ubuntu or Debian container on a GitHub runner (as root).
#
# An Ubuntu image fetches from archive.ubuntu.com and security.ubuntu.com, which runners could not
# reach at all on 2026-11-29 (every address timed out); the runner's own apt uses
# azure.archive.ubuntu.com. So that mirror is tried first, then the image's own, each twice and
# within a time limit. Debian images keep their sources.
#
#   scripts/ci-container-apt.sh --no-install-recommends curl build-essential
set -uo pipefail

# Points the Ubuntu sources at mirror $1 (22.04: sources.list; 24.04: ubuntu.sources).
use() {
    local f
    for f in /etc/apt/sources.list /etc/apt/sources.list.d/ubuntu.sources; do
        [ -f "$f" ] && sed -i -E "s#https?://([a-z]+\.)?(archive|security)\.ubuntu\.com/ubuntu/?#$1#g" "$f"
    done
}

for mirror in http://azure.archive.ubuntu.com/ubuntu/ http://archive.ubuntu.com/ubuntu/; do
    use "$mirror"
    for attempt in 1 2; do
        if timeout -k 10 180 apt-get update -qq &&
            DEBIAN_FRONTEND=noninteractive timeout -k 10 900 apt-get install -y -qq "$@" >/dev/null; then
            exit 0
        fi
        echo "apt-get failed with $mirror (attempt $attempt of 2)" >&2
        sleep 5
    done
done
exit 1
