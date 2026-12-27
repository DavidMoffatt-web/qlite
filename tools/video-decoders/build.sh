#!/usr/bin/env bash
# Builds libqlite_video.a, the AV1 (dav1d) and VP9 (libvpx) decoders that qlite.exe holds when it
# is built with `--features own-decoders`, from the releases in third_party/video-decoders/VERSION.
#
#   tools/video-decoders/build.sh [work dir]      (target/video-decoders, where build.rs looks)
#
# Needs git, meson, ninja, nasm, make, perl and the mingw-w64 compiler. Decoders only: no
# encoder, no VP8 and no HEVC code is built.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"; root="$here/../.."
. "$root/third_party/video-decoders/VERSION"
work="${1:-$root/target/video-decoders}"; mkdir -p "$work"; cd "$work"
T=x86_64-w64-mingw32

# A tag can be moved; the commit can't.
fetch() {
  [ -d "$1" ] || git clone -q --depth 1 --branch "$3" "https://github.com/$2/$1" "$1"
  [ "$(git -C "$1" rev-parse HEAD)" = "$4" ] || { echo "$1 $3 isn't commit $4" >&2; exit 1; }
}
fetch dav1d videolan "$DAV1D" "$DAV1D_COMMIT"
fetch libvpx webmproject "$LIBVPX" "$LIBVPX_COMMIT"

[ -f dav1d-build/src/libdav1d.a ] || {
  # Nothing built is run here, so no wine.
  sed '/wine/d' dav1d/package/crossfiles/$T.meson > cross.meson
  meson setup dav1d-build dav1d --cross-file cross.meson --buildtype release \
    --default-library static -Denable_tools=false -Denable_tests=false
  ninja -C dav1d-build
}
mkdir -p vpx-build; (cd vpx-build; [ -f libvpx.a ] || {
  CROSS=$T- ../libvpx/configure --target=x86_64-win64-gcc --as=nasm --disable-examples --disable-tools \
    --disable-docs --disable-unit-tests --disable-vp8 --disable-vp9-encoder --enable-vp9-highbitdepth
  make -j"$(nproc)"
})
$T-gcc -O3 -Wall -c -o qlite_video.o "$here/qlite_video.c" \
  -Idav1d/include -Idav1d-build/include -Idav1d-build/include/dav1d -Ilibvpx -Ivpx-build
# One archive, so qlite's build names one library.
rm -f libqlite_video.a
$T-ar -M <<MRI
create libqlite_video.a
addlib dav1d-build/src/libdav1d.a
addlib vpx-build/libvpx.a
addmod qlite_video.o
save
end
MRI
$T-ranlib libqlite_video.a
ls -l libqlite_video.a
