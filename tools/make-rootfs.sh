#!/bin/bash
# Build a clean test root filesystem for tools/test-package.py from an Ubuntu base tarball, with the
# packages a plain desktop has for the host libraries the package expects (no nix, no root needed:
# apt runs in a user namespace).
#   tools/make-rootfs.sh ubuntu-base-25.10-base-amd64.tar.gz OUT_DIR
# Base tarballs: https://cdimage.ubuntu.com/ubuntu-base/releases/<version>/release/
set -euo pipefail
TAR=$1 OUT=$2
[[ -e $OUT ]] && { echo "$OUT exists" >&2; exit 1; }
mkdir -p "$OUT"
tar -xzf "$TAR" -C "$OUT" --exclude='./dev/*' --no-same-owner 2>/dev/null || tar -xzf "$TAR" -C "$OUT" --exclude='dev/*' --no-same-owner
bw() { bwrap --unshare-user --uid 0 --gid 0 --bind "$OUT" / --proc /proc --dev /dev --tmpfs /tmp --share-net \
        --ro-bind /etc/resolv.conf /etc/resolv.conf --setenv PATH /usr/sbin:/usr/bin:/sbin:/bin --setenv DEBIAN_FRONTEND noninteractive "$@"; }
mkdir -p "$OUT/etc"; : >"$OUT/etc/resolv.conf"
bw apt-get -o APT::Sandbox::User=root update
bw apt-get -o APT::Sandbox::User=root install -y --no-install-recommends libvulkan1 mesa-vulkan-drivers libasound2t64 libpulse0 pulseaudio-utils \
    libfontconfig1 libxkbcommon0 libwayland-client0 libwayland-cursor0 libwayland-egl1 libx11-6 libxcursor1 libxinerama1 libxext6 libxrandr2 libxrender1 \
    libxi6 libxfixes3 libxss1 libxtst6 libxcb1 libx11-xcb1 libxcb-dri3-0 libudev1 libdbus-1-3 libsystemd0 libegl1 libglvnd0 libgbm1 libdrm2 \
    libpipewire-0.3-0t64 libgcc-s1 xvfb x11-xkb-utils xkb-data
bw ldd --version | head -1
touch "$OUT/.prim-test-rootfs"
