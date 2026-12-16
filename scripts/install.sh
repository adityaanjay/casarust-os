#!/bin/sh
# CasaRust OS installer — best-effort, Debian/Ubuntu style systems.
# Run as root. Supports: install | uninstall
set -eu

PREFIX=${PREFIX:-/usr/local}
BIN=$PREFIX/bin/casarust
CONF_DIR=/etc/casarust
DB_DIR=/var/lib/casarust
LOG_DIR=/var/log/casarust
UNIT=/etc/systemd/system/casarust.service

install() {
    [ "$(id -u)" = 0 ] || { echo "run as root"; exit 1; }
    install -m 0755 "$(dirname "$0")/../target/release/casarust" "$BIN"
    install -d -m 0755 "$CONF_DIR" "$DB_DIR" "$LOG_DIR"
    if [ ! -f "$CONF_DIR/casarust.conf" ]; then
        install -m 0644 "$(dirname "$0")/../crates/casarust/config/casarust.conf.sample" "$CONF_DIR/casarust.conf"
    fi
    install -m 0644 "$(dirname "$0")/../packaging/casarust.service" "$UNIT"
    systemctl daemon-reload
    systemctl enable --now casarust
    echo "CasaRust installed: http://$(hostname -I 2>/dev/null | awk '{print $1}'):8089"
}

uninstall() {
    systemctl disable --now casarust 2>/dev/null || true
    rm -f "$UNIT" "$BIN"
    systemctl daemon-reload
    echo "CasaRust removed. Data in $DB_DIR kept; delete manually if desired."
}

case "${1:-install}" in
    install) install ;;
    uninstall) uninstall ;;
    *) echo "usage: $0 [install|uninstall]"; exit 2 ;;
esac
