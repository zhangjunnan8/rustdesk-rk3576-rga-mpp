#!/usr/bin/env bash
# Build on the target distribution (Ubuntu 24.04 ARM64 with the Rockchip BSP).
set -euo pipefail
export LC_ALL=C
if [[ $# != 3 ]]; then
    echo "Usage: $0 rustdesk-1.5.3-aarch64.deb librustdesk.so output-directory" >&2
    exit 2
fi
test "$(dpkg --print-architecture)" = arm64
repo=$(cd "$(dirname "$0")/../.." && pwd)
upstream=$(realpath "$1")
core=$(realpath "$2")
mkdir -p "$3"
output=$(realpath "$3")
version='1.5.3+rk3576.1'
asset='rustdesk-rk3576-rga-mpp-1.5.3-r1-arm64.deb'
echo "fa85e8d3ccd45e2e303c2d1359af5dc51aa93d880e39ba47c9b04bfabd82ae19  $upstream" | sha256sum -c -
readelf -h "$core" | grep -E 'Machine:.*AArch64' >/dev/null
grep -aFq 'RGA BGRA to shared MPP NV12 input active' "$core"
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
cd "$stage"
root=$stage/debian/rustdesk
mkdir -p "$root"
dpkg-deb -R "$upstream" "$root"
dropins=usr/lib/systemd/system/rustdesk.service.d
lib=usr/lib/rustdesk-rk3576/librustdesk.so
docs=usr/share/doc/rustdesk-rk3576
bridge_exports() {
    nm -D --defined-only "$1" | awk '$NF ~ /^wire_/ {print $NF}' | sort -u
}
bridge_exports "$root/usr/share/rustdesk/lib/librustdesk.so" > exports-stock
bridge_exports "$core" > exports-custom
test -s exports-stock
diff -u exports-stock exports-custom
install -D -m 0644 "$core" "$root/$lib"
install -D -m 0644 "$repo/res/rkmpp/INSTALL.zh-CN.md" "$root/$docs/INSTALL.zh-CN.md"
install -m 0644 "$repo/LICENCE" "$root/$docs/LICENSE"
install -D -m 0755 "$repo/res/rkmpp/headless-vblank.sh" "$root/usr/lib/rustdesk-rk3576/headless-vblank.sh"
install -d "$root/$dropins" "$root/usr/bin"
ln -sfn /usr/share/rustdesk/rustdesk "$root/usr/bin/rustdesk"
sed 's|^ExecStop=pkill |ExecStop=/usr/bin/pkill |' "$root/usr/share/rustdesk/files/systemd/rustdesk.service" > "$root/usr/lib/systemd/system/rustdesk.service"
printf '%s\n' '[Service]' "BindReadOnlyPaths=/$lib:/usr/share/rustdesk/lib/librustdesk.so" > "$root/$dropins/30-k7-mpp.conf"

# dpkg owns the unit and symlink. Keep operator settings and honor policy-rc.d in chroots.
rm -f "$root/DEBIAN/"{preinst,prerm,postinst,postrm}
cat >"$root/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = configure ]; then
    if deb-systemd-helper --quiet was-enabled rustdesk.service; then
        deb-systemd-helper enable rustdesk.service >/dev/null
    else
        deb-systemd-helper update-state rustdesk.service
    fi
    if [ -d /run/systemd/system ]; then
        systemctl daemon-reload
        if [ -n "${2:-}" ]; then action=restart; else action=start; fi
        deb-systemd-invoke "$action" rustdesk.service
    fi
fi
EOF
cat >"$root/DEBIAN/prerm" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = remove ] && [ -d /run/systemd/system ]; then
    deb-systemd-invoke stop rustdesk.service
fi
EOF
cat >"$root/DEBIAN/postrm" <<'EOF'
#!/bin/sh
set -e
case "$1" in
    remove|purge)
        if [ "$1" = purge ]; then deb-systemd-helper purge rustdesk.service >/dev/null; fi
        if [ -d /run/systemd/system ]; then systemctl daemon-reload; fi
        ;;
esac
EOF
chmod 0755 "$root/DEBIAN/"{prerm,postinst,postrm}
printf 'Source: rustdesk\n\nPackage: rustdesk\nArchitecture: arm64\n' >debian/control
printf 'librockchip_mpp 1 librockchip-mpp1 (>= 1.5.0-1)\nlibrga 2 librga2 (>= 2.2.0-1)\n' >debian/shlibs.local
native_deps=$(dpkg-shlibdeps -O -e"$root/$lib")
upstream_deps=$(dpkg-deb -f "$upstream" Depends)
cat >"$root/DEBIAN/control" <<EOF
Package: rustdesk
Version: $version
Architecture: arm64
Section: net
Priority: optional
Maintainer: RK3576 RustDesk contributors <zhangjunnan8@users.noreply.github.com>
Homepage: https://github.com/zhangjunnan8/rustdesk-rk3576-rga-mpp
Depends: init-system-helpers, procps, $upstream_deps, ${native_deps#shlibs:Depends=}
Recommends: $(dpkg-deb -f "$upstream" Recommends)
Installed-Size: $(du -sk --exclude=DEBIAN "$root" | cut -f1)
Description: RustDesk remote desktop with RK3576 RGA and MPP H.264 encoding
 Includes the upstream 1.5.3 Flutter desktop and a service-side core
 for X11 capture, RGA color conversion and Rockchip MPP hardware encoding.
EOF
(
    cd "$root"
    find . -path ./DEBIAN -prune -o -type f -printf '%P\0' | sort -z | xargs -0 md5sum > DEBIAN/md5sums
)
dpkg-deb --root-owner-group -Zxz -z5 --threads-max=2 -b "$root" "$stage/$asset"
install -m 0644 "$stage/$asset" "$output/$asset"
(cd "$output" && sha256sum "$asset" > SHA256SUMS)
