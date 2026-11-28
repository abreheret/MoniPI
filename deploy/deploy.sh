#!/usr/bin/env bash
# Build for the Raspberry Pi (aarch64) on your computer, upload the binary and restart the systemd service.
#
#   PI=pi@raspberrypi.local ./deploy/deploy.sh
#
# Needs: zig (brew install zig), cargo-zigbuild (cargo install cargo-zigbuild --locked),
#        rustup target add aarch64-unknown-linux-gnu. `sudo` on the Pi asks for its password (ssh -t).
#
# Installs /usr/local/bin/monipi and /etc/systemd/system/monipi.service (replaced at each deploy), creates the
# system user monipi if needed, and installs /etc/monipi/config.toml from config.example.toml ONLY if the Pi
# has none yet: it holds your settings, edit it on the Pi.
set -euo pipefail
PI="${PI:?set PI=user@host (the SSH target of the Raspberry Pi)}"
cd "$(dirname "$0")/.."

cargo test
cargo zigbuild --release --target aarch64-unknown-linux-gnu.2.36   # .2.36 = glibc floor (Raspberry Pi OS has >= 2.36)
BIN=target/aarch64-unknown-linux-gnu/release/monipi

scp "$BIN" "$PI:/tmp/monipi.new"
scp deploy/monipi.service "$PI:/tmp/monipi.service"
scp config.example.toml "$PI:/tmp/monipi-config.example.toml"
scp deploy/remote-install.sh "$PI:/tmp/monipi-install.sh"
# A real terminal (ssh -t) is needed for the sudo password prompt; that is why the remote steps are a file.
ssh -t "$PI" "sudo bash /tmp/monipi-install.sh; rm -f /tmp/monipi-install.sh"
