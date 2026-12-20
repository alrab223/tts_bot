#!/bin/sh
set -eu

case "$(uname -m)" in
    x86_64|amd64) ;;
    *) printf '%s\n' 'This setup script requires an x86_64 WSL host.' >&2; exit 1 ;;
esac
for tool in sudo debootstrap tar wslpath; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        printf 'Missing command: %s. See MIGRATION_TEST.md.\n' "$tool" >&2
        exit 1
    fi
done
keyring=/usr/share/keyrings/debian-archive-keyring.gpg
if [ ! -f "$keyring" ]; then
    printf '%s\n' 'Debian archive keyring not found. Install debian-archive-keyring.' >&2
    exit 1
fi
base="$HOME/.cache/tts-bot-debian10"
stamp=$(date +%Y%m%d-%H%M%S)-$$
rootfs="$base/rootfs-$stamp"
archive="$base/debian10-amd64-$stamp.tar"
mkdir -p "$base"
if [ -e "$rootfs" ] || [ -e "$archive" ]; then
    printf '%s\n' 'Output already exists; no files were overwritten.' >&2
    exit 1
fi
printf '%s\n' 'Creating Debian 10 rootfs from the signed Debian archive. This may take several minutes.'
sudo debootstrap --arch=amd64 --variant=minbase --keyring="$keyring" buster "$rootfs" http://archive.debian.org/debian/
sudo tar --numeric-owner -C "$rootfs" -cpf "$archive" .
printf '\nWSL import tar (Windows path):\n'
wslpath -w "$archive"
printf '%s\n' 'Rootfs and tar were retained. See MIGRATION_TEST.md for import and setup.'
