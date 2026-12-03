#!/bin/sh
# 用法: ./install.sh   (不需要 sudo，安裝成使用者的 systemd user service)
# 服務已安裝過時只更新執行檔並重新啟動，不動 service 設定
set -e
cd "$(dirname "$0")"
case "$(uname -m)" in
    aarch64|arm64) bin=../../bin/tw-index-aarch64 ;;
    *) bin=../../bin/tw-index ;;
esac
dest="$HOME/.local/bin/tw-index"
unit="$HOME/.config/systemd/user/tw-index.service"

# 先複製到暫存檔再 rename，執行中的程式也能直接替換（避免 Text file busy）
install -D -m 755 "$bin" "$dest.new"
mv -f "$dest.new" "$dest"

if [ -f "$unit" ]; then
    echo "已更新 $dest（服務已安裝，未變更），重新啟動以套用新版"
    systemctl --user restart tw-index.service
    systemctl --user status tw-index.service --no-pager || true
    exit 0
fi

install -D -m 644 tw-index.service "$unit"
systemctl --user daemon-reload
systemctl --user enable --now tw-index.service
systemctl --user status tw-index.service --no-pager || true
