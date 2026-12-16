#!/bin/sh
# Builds a Debian package from a release build. Usage: packaging/build-deb.sh
set -eu
cd "$(dirname "$0")/.."
[ -f target/release/casarust ] || cargo build --release
STAGE=$(mktemp -d)
cp -r packaging/DEBIAN "$STAGE"
install -D -m 0755 target/release/casarust "$STAGE/usr/local/bin/casarust"
install -D -m 0644 crates/casarust/config/casarust.conf.sample "$STAGE/etc/casarust/casarust.conf.sample"
install -D -m 0644 packaging/casarust.service "$STAGE/etc/systemd/system/casarust.service"
dpkg-deb --root-owner-group --build "$STAGE" target/casarust_0.1.0_amd64.deb
rm -rf "$STAGE"
echo "built target/casarust_0.1.0_amd64.deb"
