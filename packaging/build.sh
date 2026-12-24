#!/bin/sh
# Build rexia and package it as .deb, .rpm, .pkg.tar.zst and AppImage in dist/.
#
#   packaging/build.sh [VERSION]
#
# VERSION defaults to Cargo.toml's and must match it when given, so a release
# tag can't publish packages that report another version. Needs the tools from
# packaging/build-deps.sh. Set REXIA_SKIP_BUILD=1 to package an existing
# target/release build.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

cargo_version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
version=${1:-$cargo_version}
version=${version#v}
if [ "$version" != "$cargo_version" ]; then
  echo "Version $version doesn't match Cargo.toml ($cargo_version)." >&2
  exit 1
fi

arch=$(uname -m)
case "$arch" in
  x86_64) nfpm_arch=amd64 ;;
  aarch64) nfpm_arch=arm64 ;;
  *)
    echo "Unsupported architecture: $arch" >&2
    exit 1
    ;;
esac

dist=$root/dist
stage=$dist/stage
appdir=$dist/AppDir
rm -rf "$stage" "$appdir"
mkdir -p "$dist"

if [ "${REXIA_SKIP_BUILD:-}" != 1 ]; then
  # Leave REXIA_BIND_HELPER unset so the client looks for the helper in
  # /usr/libexec, where these packages install it.
  env -u REXIA_BIND_HELPER cargo build --locked --release --bins
fi

stage_common() {
  prefix=$1
  install -Dm755 -s target/release/rexia "$prefix/bin/rexia"
  install -Dm644 resources/dev.hackr.rexia.desktop \
    "$prefix/share/applications/dev.hackr.rexia.desktop"
  install -Dm644 resources/dev.hackr.rexia.svg \
    "$prefix/share/icons/hicolor/scalable/apps/dev.hackr.rexia.svg"
  install -Dm644 resources/noctalia/rexia.toml "$prefix/share/rexia/noctalia/rexia.toml"
  install -d "$prefix/share/doc/rexia/program-icons" "$prefix/share/doc/rexia/themes"
  cp assets/programs/README.md assets/programs/SOURCES.md assets/programs/catalog.json \
    "$prefix/share/doc/rexia/program-icons/"
  cp -r assets/programs/licenses "$prefix/share/doc/rexia/program-icons/"
  cp assets/themes/README.md assets/themes/LICENSE "$prefix/share/doc/rexia/themes/"
}

stage_common "$stage/usr"
install -Dm755 -s target/release/rexia-bind-port "$stage/usr/libexec/rexia-bind-port"
install -Dm644 resources/dev.hackr.rexia.bind-port.policy \
  "$stage/usr/share/polkit-1/actions/dev.hackr.rexia.bind-port.policy"
desktop-file-validate "$stage/usr/share/applications/dev.hackr.rexia.desktop"

for format in deb rpm archlinux; do
  (
    cd "$stage"
    VERSION=$version NFPM_ARCH=$nfpm_arch \
      nfpm package --config "$root/packaging/nfpm.yaml" --packager "$format" --target "$dist/"
  )
done

# The AppImage leaves out the port helper: polkit only trusts a system-owned
# helper, which a mounted AppImage can't provide.
stage_common "$appdir/usr"
export APPIMAGE_EXTRACT_AND_RUN=1
linuxdeploy --appdir "$appdir" \
  --executable "$appdir/usr/bin/rexia" \
  --desktop-file "$appdir/usr/share/applications/dev.hackr.rexia.desktop" \
  --icon-file "$appdir/usr/share/icons/hicolor/scalable/apps/dev.hackr.rexia.svg"
ARCH=$arch appimagetool --no-appstream "$appdir" "$dist/rexia-$version-$arch.AppImage"

rm -rf "$stage" "$appdir"
ls -l "$dist"
