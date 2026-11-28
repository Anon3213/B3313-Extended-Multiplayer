#!/bin/sh
# Installs b3313-server as a systemd service, or upgrades one installed so: run it as root from
# the folder it came in (sudo ./install.sh). Settings, key and bans already there are kept.
#
#   /usr/local/bin/b3313-server, b3313-server-console   the server, and its console
#   /etc/b3313-server/server.conf                        its settings
#   /var/lib/b3313-server/                               its key and bans
#   /etc/systemd/system/b3313-server.{service,socket}    the service and its console's pipe
#   /usr/local/share/doc/b3313-server/                   its guide, notices and licenses
#
# DESTDIR=<folder> puts the files under that folder instead, and leaves out the system user,
# the ownership and systemd, for packaging.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=${DESTDIR:-}
conf=$root/etc/b3313-server/server.conf

if [ -z "$root" ]; then
    if [ "$(id -u)" -ne 0 ]; then
        echo "Run it as root: sudo $0" >&2
        exit 1
    fi
    if ! command -v systemctl >/dev/null 2>&1; then
        echo "This machine has no systemd. Run b3313-server yourself instead; HOSTING.md says how." >&2
        exit 1
    fi
fi

install -d -m 0755 "$root/usr/local/bin" "$root/usr/local/share/doc/b3313-server" \
    "$root/etc/b3313-server" "$root/etc/systemd/system"
install -m 0755 "$here/b3313-server" "$here/b3313-server-console" "$root/usr/local/bin/"
install -m 0644 "$here/HOSTING.md" "$here/server.example.conf" "$here/LICENSE.txt" \
    "$here/NOTICE.md" "$here/THIRD-PARTY-LICENSES.txt" "$root/usr/local/share/doc/b3313-server/"
install -m 0644 "$here/b3313-server.service" "$here/b3313-server.socket" \
    "$root/etc/systemd/system/"

made_settings=no
if [ ! -e "$conf" ]; then
    # Every default, then what a service needs: other machines let in, and its key and bans
    # where it may write them.
    "$here/b3313-server" --init "$conf" >/dev/null
    sed -i \
        -e 's|^listen = .*|listen = 0.0.0.0:41313|' \
        -e 's|^key_file =.*|key_file = /var/lib/b3313-server/server.key|' \
        -e 's|^ban_file =.*|ban_file = /var/lib/b3313-server/bans.txt|' \
        "$conf"
    made_settings=yes
fi

if [ -n "$root" ]; then
    echo "Installed under $root."
    exit 0
fi

if ! id b3313 >/dev/null 2>&1; then
    useradd --system --home-dir /var/lib/b3313-server --no-create-home \
        --shell /usr/sbin/nologin b3313
fi
# Its passwords are for the server and root alone.
chown root:b3313 "$conf"
chmod 0640 "$conf"

systemctl daemon-reload
systemctl enable --quiet b3313-server.socket b3313-server.service
# Started, or started again on an upgrade: players' games join the new one by themselves.
systemctl restart b3313-server.socket b3313-server.service

echo
/usr/local/bin/b3313-server --check --config "$conf"
echo
if [ "$made_settings" = yes ]; then
    echo "Installed and started. Next:"
    echo "  1. Set a password, and a host password if you want a host, in $conf:"
    echo "     sudo nano $conf    then    sudo systemctl reload b3313-server"
    echo "  2. Let UDP port 41313 through the firewall, as: sudo ufw allow 41313/udp"
else
    echo "Upgraded and started again, with the settings in $conf."
fi
echo "  The log, with the join code to give players:  journalctl -u b3313-server -f"
echo "  The server's console:                         sudo b3313-server-console"
