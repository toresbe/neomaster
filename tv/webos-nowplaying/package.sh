#!/bin/sh
# Build the webOS IPK without the webOS CLI (ares-package does the same; either works):
#   ./package.sh            -> no.toresbe.neomaster.nowplaying_<version>_all.ipk
# Install on a rooted TV:   scp it over, then on the TV
#   luna-send-pub -i -f luna://com.webos.appInstallService/dev/install '{"id":"com.ares.defaultName","ipkUrl":"/tmp/<file>.ipk","subscribe":true}'
# or with the webOS CLI / webosbrew dev-manager: ares-install <file>.ipk
set -eu
here=$(cd "$(dirname "$0")" && pwd)
app="$here/app"
id=$(sed -n 's/.*"id": *"\([^"]*\)".*/\1/p' "$app/appinfo.json" | head -1)
version=$(sed -n 's/.*"version": *"\([^"]*\)".*/\1/p' "$app/appinfo.json" | head -1)
out="${1:-$here/${id}_${version}_all.ipk}"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

mkdir -p "$work/data/usr/palm/applications/$id" "$work/data/usr/palm/packages/$id" "$work/control"
cp -r "$app/." "$work/data/usr/palm/applications/$id/"
cat > "$work/data/usr/palm/packages/$id/packageinfo.json" <<JSON
{
  "app": "$id",
  "id": "$id",
  "loc_name": "N.MUSIC",
  "package_format_version": 2,
  "vendor": "neomaster",
  "version": "$version"
}
JSON
size=$(du -sk "$work/data" | cut -f1)
cat > "$work/control/control" <<CTRL
Package: $id
Version: $version
Section: misc
Priority: optional
Architecture: all
Installed-Size: $size
Maintainer: neomaster
Description: N.MUSIC now playing from Music Assistant, for the BeoMaster 5's neomaster
webOS-Package-Format-Version: 2
webOS-Packager-Version: x.y.x
CTRL
printf '2.0\n' > "$work/debian-binary"
(cd "$work/control" && tar --owner=0 --group=0 -czf ../control.tar.gz ./control)
(cd "$work/data" && tar --owner=0 --group=0 -czf ../data.tar.gz ./usr)
rm -f "$out"
(cd "$work" && ar rc "$out" debian-binary control.tar.gz data.tar.gz)
echo "$out"
