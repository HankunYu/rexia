#!/bin/sh
# Install a built package on a fresh distribution (run as root in its container)
# and check that rexia starts and every library it links or loads is present.
#
#   packaging/smoke-test.sh dist/rexia_0.1.0-1_amd64.deb
set -eu

package=$(realpath "$1")

case "$package" in
  *.deb)
    apt-get update
    DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends "$package"
    ;;
  *.rpm)
    if command -v dnf >/dev/null 2>&1; then
      dnf install -y "$package"
    else
      zypper --non-interactive install --allow-unsigned-rpm "$package"
    fi
    ;;
  *.pkg.tar.zst)
    pacman -Sy --noconfirm
    pacman -U --noconfirm "$package"
    ;;
  *.AppImage)
    cd "$(mktemp -d)"
    cp "$package" rexia.AppImage
    chmod +x rexia.AppImage
    ./rexia.AppImage --appimage-extract >/dev/null
    # Ubuntu's base image has no graphics libraries; a desktop always does.
    apt-get update
    DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      libegl1 libfontconfig1 libfreetype6 libvulkan1 libwayland-client0 libwayland-egl1 libxcb1
    binary=$PWD/squashfs-root/usr/bin/rexia
    ;;
  *)
    echo "Unknown package type: $package" >&2
    exit 1
    ;;
esac

binary=${binary:-/usr/bin/rexia}

if ldd "$binary" | grep 'not found'; then
  exit 1
fi

if command -v ldconfig >/dev/null 2>&1; then
  ldconfig_bin=ldconfig
else
  ldconfig_bin=/sbin/ldconfig
fi
for library in libEGL.so.1 libvulkan.so.1 libwayland-client.so.0 libwayland-egl.so.1; do
  if ! "$ldconfig_bin" -p | grep -q "$library"; then
    echo "Missing $library, which rexia loads at run time." >&2
    exit 1
  fi
done

"$binary" --help >/dev/null
"$binary" --noctalia-template | grep -q 'share/rexia/noctalia/rexia.toml'

case "$package" in
  *.AppImage) ;;
  *)
    test -x /usr/libexec/rexia-bind-port
    test -f /usr/share/polkit-1/actions/dev.hackr.rexia.bind-port.policy
    test -f /usr/share/applications/dev.hackr.rexia.desktop
    ;;
esac

echo "rexia smoke test passed: $(basename "$package")"
