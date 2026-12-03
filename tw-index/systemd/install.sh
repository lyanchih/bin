#!/bin/sh
# 用法: ./install.sh   (不需要 sudo，安裝成使用者的 systemd user service)
set -e
cd "$(dirname "$0")"
case "$(uname -m)" in
    aarch64|arm64) bin=../../bin/tw-index-aarch64 ;;
    *) bin=../../bin/tw-index ;;
esac
install -D -m 755 "$bin" "$HOME/.local/bin/tw-index"
install -D -m 644 tw-index.service "$HOME/.config/systemd/user/tw-index.service"
systemctl --user daemon-reload
systemctl --user enable --now tw-index.service
systemctl --user status tw-index.service --no-pager || true
