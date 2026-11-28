#!/usr/bin/env bash
# Runs ON the Raspberry Pi, as root (copied and started by deploy.sh). Installs the new binary and restarts
# the service.
set -euo pipefail
[ "$(id -u)" = 0 ] || { echo "run as root: sudo bash $0" >&2; exit 1; }

# System user: reads the Docker socket (group docker) and the journal (group adm), nothing else.
if ! id monipi >/dev/null 2>&1; then
    groups=adm
    getent group docker >/dev/null && groups="$groups,docker"
    useradd --system --no-create-home --home-dir /var/lib/monipi --shell /usr/sbin/nologin --groups "$groups" monipi
    echo "user monipi created (groups $groups)"
fi

install -m 755 -o root -g root /tmp/monipi.new /usr/local/bin/monipi
install -m 644 -o root -g root /tmp/monipi.service /etc/systemd/system/monipi.service
install -d -m 755 /etc/monipi
if [ ! -f /etc/monipi/config.toml ]; then
    install -m 644 -o root -g root /tmp/monipi-config.example.toml /etc/monipi/config.toml
    echo "configuration installed: /etc/monipi/config.toml (edit it, then: sudo systemctl restart monipi)"
else
    echo "configuration kept: /etc/monipi/config.toml"
fi
rm -f /tmp/monipi.new /tmp/monipi.service /tmp/monipi-config.example.toml

# Refuse to restart on a broken configuration: the running version keeps going.
sudo -u monipi /usr/local/bin/monipi --config /etc/monipi/config.toml check >/dev/null

systemctl daemon-reload
systemctl enable monipi
systemctl restart monipi
sleep 2
systemctl is-active monipi
/usr/local/bin/monipi version
