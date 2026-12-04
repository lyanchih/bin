# tw-index

台灣指數觀察浮動視窗（加權指數 / 台指期日夜盤 / 自選台股）。純 Rust X11、musl 靜態單一執行檔。

```
TW ▪ 13:30:05 H            _ ⚙ ✕
            LAST             OPEN%   PREV%
TAIEX   42043.09 (+792.15)  +2.02%  +1.92%
TXF N      42181    (+181)  +0.45%  +0.43%
0050       99.20   (+1.90)  +2.16%  +1.95%
```

- 列：`TAIEX` 加權指數、`TXF` 台指期近月（夜盤時標 `N`）、其後為自選股（預設 `0050`）
- 欄：`LAST` 最新價（括號內為相對前一收盤的漲跌點數 / 元）、`OPEN%` 相對當日開盤、`PREV%` 相對前一收盤；整列顏色依相對前收：紅漲綠跌
- 滑鼠移到自選股那一列會顯示公司中文簡稱（如 `瑞昱`、`台積電`）；字型取自系統（`fc-match` 的繁中字型，或 Noto Sans CJK / Droid Sans Fallback），找不到中文字型時不顯示
- 標題列：綠點 = 目前在更新時段，灰點 = 休息中；時間為最後更新時間（紅色 = 抓取失敗）；`H` = location home

## 更新時段（台北時間）

| 時段 | 條件 | 更新內容 |
|---|---|---|
| 週一～五 08:30–14:00 | 所有 location | 指數、台指期日盤、自選股，每 10 秒 |
| 工作日 15:00 – 隔日 05:00 | 只有 `home` | 只更新台指期夜盤，每 10 秒 |
| 其他時間 | | 不抓取，保留最後數值（啟動時會先抓一次） |

台指期（近月）比較基準，「收盤」一律指該盤結束時的最後成交價，不是結算價 / 期交所參考價：

- **日盤**：`OPEN%` = 日盤開盤，`PREV%` = 前一交易日日盤收盤價
  （取自期交所每日行情下載的「收盤價」，同一契約月份；每天抓一次，快取在 `~/.config/tw-index/txf_close.json`）
- **夜盤**（home）：`OPEN%` = 夜盤開盤，`PREV%` = 當工作日日盤收盤價（最後成交價）

資料來源：TWSE MIS（`mis.twse.com.tw`，上市 / 上櫃皆可）、TAIFEX MIS（`mis.taifex.com.tw`）、TAIFEX 每日行情（`www.taifex.com.tw/cht/3/futDataDown`）。不判斷國定假日，休市日只是數值不變。

## 操作

- 拖曳視窗任意空白處移動，放開即存位置；`✕` 關閉時也會存
- 第一次啟動、沒有存過座標或座標不在任何螢幕上時，視窗置於主螢幕中央
- `_` 縮小：只顯示 TAIEX 最新價、漲跌點數與 PREV%（顏色同上），如 `42043.09 (+792.15) +1.92%`；縮小時點一下（不拖曳）恢復，狀態會記住
- `⚙` 開啟設定視窗：
  - `LOCATION`：`HOME` / `WORK`（預設 `WORK`）
  - `SIZE`：`1X` / `1.5X`（1.5X 為原本的 2 倍像素，1X 為其 2/3；config 中 `scale` 仍存 `1` / `2`）
  - `STOCKS`：`✕` 移除；在輸入框輸入代號（4–6 碼英數，如 `2330`、`00878`、`00631L`）按 Enter 或 `ADD` 新增，最多 12 檔
- 右鍵或 `r`：立即刷新

設定存在 `~/.config/tw-index/config.json`：

```json
{
  "x": 3628,
  "y": 626,
  "location": "work",
  "scale": 1,
  "compact": false,
  "codes": ["0050"]
}
```

## 安裝為 systemd user service

tw-index 是桌面視窗程式，必須跑在登入後的圖形 session，請用 **user service**（不要用 `/etc/systemd/system`，拿不到 `DISPLAY` / `XAUTHORITY`）。

```bash
./systemd/install.sh
```

會把 `bin/tw-index`（ARM64 為 `bin/tw-index-aarch64`）裝到 `~/.local/bin/tw-index`，
`systemd/tw-index.service` 裝到 `~/.config/systemd/user/`，並 `enable --now`。之後每次登入桌面自動啟動，登出時停止。

已經安裝過服務時再跑一次 `install.sh`，只會更新執行檔並自動 `systemctl --user restart`，不動 service 設定。

按 `✕` 關閉為正常結束，不會被 systemd 重啟；要再開啟：

```bash
systemctl --user start tw-index.service
systemctl --user status tw-index.service
journalctl --user -u tw-index.service -f
```

停用：

```bash
systemctl --user disable --now tw-index.service
rm ~/.config/systemd/user/tw-index.service ~/.local/bin/tw-index
systemctl --user daemon-reload
```

非 GNOME 桌面若 user service 拿不到 `DISPLAY`，在桌面自動啟動腳本加
`systemctl --user import-environment DISPLAY XAUTHORITY`。

## 建置

```bash
cd tw-index
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
cargo build --release                                      # x86_64（.cargo/config 預設 target）
cargo build --release --target aarch64-unknown-linux-musl  # ARM64
cp target/x86_64-unknown-linux-musl/release/tw-index ../bin/tw-index
cp target/aarch64-unknown-linux-musl/release/tw-index ../bin/tw-index-aarch64
```
