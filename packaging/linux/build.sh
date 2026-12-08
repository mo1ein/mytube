#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
binary="${1:-target/release/mytube}"
output="${2:-target/install/linux}"
formats="${3:-deb}"
test -x "$binary"

version="$(sed -n 's/^version = "\([^"]*\)"$/\1/p' Cargo.toml)"
arch="$(dpkg --print-architecture)"
case "$formats:$arch" in
    deb:*|all:amd64) ;;
    *) echo 'Use deb for the host architecture or all on x86-64.' >&2; exit 1 ;;
esac
# Use the newest glibc symbol imported by this build, including on non-Ubuntu builders.
glibc="$(objdump -T "$binary" | sed -n 's/.*(GLIBC_\([0-9.]*\)).*/\1/p' | sort -Vu | tail -n 1)"
test -n "$glibc"
mkdir -p "$output"
output="$(cd "$output" && pwd)"
work="$(mktemp -d "$output/package-stage.XXXXXX")"
trap 'rm -r "$work"' EXIT
stage="$work/root"
mkdir "$stage"
chmod 755 "$stage"
install -D -m 755 "$binary" "$stage/usr/bin/mytube"
python3 packaging/stream-tools.py "linux-$arch" "$stage/usr/lib/mytube"
install -D -m 644 packaging/linux/mytube.desktop "$stage/usr/share/applications/mytube.desktop"
install -D -m 644 assets/mytube.png "$stage/usr/share/icons/hicolor/256x256/apps/mytube.png"
install -D -m 644 assets/Inter-LICENSE.txt "$stage/usr/share/doc/mytube/copyright"
for license in assets/*-LICENSE.txt; do
    install -m 644 "$license" "$stage/usr/share/doc/mytube/"
done

if [ "$formats" = all ]; then
    size="$(du -sb "$stage/usr" | cut -f1)"
    cat > "$stage/.PKGINFO" <<PKGINFO
pkgname = mytube
pkgbase = mytube
pkgver = $version-1
pkgdesc = Desktop library for local videos
url = https://github.com/mo1ein/mytube
builddate = ${SOURCE_DATE_EPOCH:-$(date +%s)}
packager = MyTube contributors
size = $size
arch = x86_64
depend = glibc>=$glibc
depend = libgcc
depend = libglvnd
depend = libx11
depend = libxcursor
depend = libxi
depend = libxrandr
depend = libxkbcommon
depend = libxkbcommon-x11
depend = wayland
depend = mpv
depend = ffmpeg
depend = python>=3.10
depend = curl
depend = ca-certificates
depend = xdg-utils
depend = zenity
depend = polkit
optdepend = xdg-desktop-portal: native file chooser
PKGINFO
    bsdtar --format=mtree --options='!all,use-set,type,uid,gid,mode,time,size,md5,sha256,link' \
        --uid 0 --gid 0 -czf "$work/.MTREE" -C "$stage" .PKGINFO usr
    tar --zstd --owner=0 --group=0 --numeric-owner -cf "$output/mytube-$version-1-x86_64.pkg.tar.zst" \
        -C "$stage" .PKGINFO -C "$work" .MTREE -C "$stage" usr
    rm "$stage/.PKGINFO"

    rpmbuild -bb --target x86_64 \
        --define "_topdir $work/rpm" --define "_rpmdir $output" --define '_rpmfilename %{NAME}-%{VERSION}-%{RELEASE}.%{ARCH}.rpm' \
        --define "mytube_version $version" --define "mytube_payload $stage" packaging/linux/mytube.spec
fi

mkdir -p "$stage/DEBIAN"
cat > "$stage/DEBIAN/control" <<CONTROL
Package: mytube
Version: $version
Section: video
Priority: optional
Architecture: $arch
Maintainer: MyTube contributors
Depends: libc6 (>= $glibc), libgcc-s1, libgl1, libegl1, libx11-6, libxcursor1, libxi6, libxrandr2, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, mpv, libmpv2, ffmpeg, python3 (>= 3.10), curl, ca-certificates, xdg-utils, zenity, pkexec | policykit-1
Recommends: xdg-desktop-portal
Description: Desktop library for local videos
 Index, browse, organize, and play video files stored on local drives.
CONTROL
dpkg-deb --root-owner-group --build "$stage" "$output/mytube_${version}_${arch}.deb"
