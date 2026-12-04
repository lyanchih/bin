use crate::config::config_dir;
use crate::http::{http_request, http_request_bytes};
use crate::json::{self, Json};
use crate::time_util;
use std::fs;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const TWSE_URL: &str = "https://mis.twse.com.tw/stock/api/getStockInfo.jsp";
const TAIFEX_URL: &str = "https://mis.taifex.com.tw/futures/api/getQuoteList";
const TAIFEX_DAILY_URL: &str = "https://www.taifex.com.tw/cht/3/futDataDown";
const UA: &str = "Mozilla/5.0 (X11; Linux x86_64) tw-index";

#[derive(Debug, Clone, Copy, Default)]
pub struct Quote {
    pub last: Option<f64>,
    pub open: Option<f64>,
    /// Reference close the "vs prev" column compares against
    pub prev: Option<f64>,
}

impl Quote {
    pub fn pct_vs(&self, base: Option<f64>) -> Option<f64> {
        let (last, base) = (self.last?, base?);
        (base != 0.0).then(|| (last - base) / base * 100.0)
    }

    /// Points vs previous close
    pub fn change(&self) -> Option<f64> {
        Some(self.last? - self.prev?)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchKind {
    /// Index, stocks and futures
    All,
    /// Night session: only the TX futures move
    FuturesOnly,
}

#[derive(Debug, Clone, Default)]
pub struct Stock {
    pub code: String,
    /// Short company name from TWSE/TPEx (e.g. 瑞昱); None when the code is unknown
    pub name: Option<String>,
    pub quote: Quote,
}

/// Result of one fetch round; `None` fields mean "not fetched this round".
#[derive(Debug, Clone, Default)]
pub struct Update {
    pub taiex: Option<Quote>,
    pub stocks: Option<Vec<Stock>>,
    pub txf: Option<Quote>,
    pub txf_night: bool,
    pub error: Option<String>,
}

fn num(v: Option<&Json>) -> Option<f64> {
    let s = v?.as_str()?;
    s.parse::<f64>().ok().filter(|x| *x > 0.0)
}

// ---------------------------------------------------------------- TWSE / TPEx

fn twse_quote(item: &Json) -> Quote {
    // z = last trade; "-" when the latest tick had no trade, fall back to pz / best bid
    let first_bid = item
        .get("b")
        .and_then(|v| v.as_str())
        .and_then(|s| s.split('_').next())
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|x| *x > 0.0);
    Quote {
        last: num(item.get("z")).or(num(item.get("pz"))).or(first_bid),
        open: num(item.get("o")),
        prev: num(item.get("y")),
    }
}

fn fetch_twse(codes: &[String]) -> Result<(Quote, Vec<Stock>), String> {
    // Codes may be listed on TWSE (tse_) or TPEx (otc_); ask for both and keep whichever exists.
    let mut channels = vec!["tse_t00.tw".to_string()];
    for c in codes {
        let c = c.to_ascii_lowercase();
        channels.push(format!("tse_{c}.tw"));
        channels.push(format!("otc_{c}.tw"));
    }
    let url = format!(
        "{TWSE_URL}?ex_ch={}&json=1&delay=0",
        channels.join("%7C")
    );
    let body = http_request("GET", &url, &[("User-Agent", UA)], None, 10)?;
    let doc = json::parse(&body)?;
    let items = doc
        .get("msgArray")
        .and_then(|v| v.as_array())
        .ok_or("TWSE: missing msgArray")?;

    let mut taiex = Quote::default();
    let mut found: Vec<Stock> = Vec::new();
    for item in items {
        let Some(c) = item.get("c").and_then(|v| v.as_str()) else {
            continue;
        };
        let quote = twse_quote(item);
        if c == "t00" {
            taiex = quote;
        } else {
            found.push(Stock {
                code: c.to_ascii_uppercase(),
                name: item.get("n").and_then(|v| v.as_str()).map(|n| n.trim().to_string()),
                quote,
            });
        }
    }

    let stocks = codes
        .iter()
        .map(|code| {
            found
                .iter()
                .find(|s| &s.code == code)
                .cloned()
                .unwrap_or_else(|| Stock {
                    code: code.clone(),
                    ..Default::default()
                })
        })
        .collect();
    Ok((taiex, stocks))
}

// ---------------------------------------------------------------- TAIFEX

struct Contract {
    /// Delivery month, yyyymm
    month: String,
    date: u32,
    last: Option<f64>,
    open: Option<f64>,
}

/// "TXFL6-F" -> "202612" (month letter A..L, last digit of the year).
fn contract_month(symbol: &str, date: u32) -> Option<String> {
    let b = symbol.strip_prefix("TXF")?.as_bytes();
    let month = match b.first()? {
        c @ b'A'..=b'L' => (c - b'A' + 1) as u32,
        _ => return None,
    };
    let digit = (*b.get(1)? as char).to_digit(10)?;
    let this_year = date / 10000;
    let mut year = this_year / 10 * 10 + digit;
    if year < this_year {
        year += 10;
    }
    Some(format!("{year}{month:02}"))
}

/// TX contracts, nearest month first. market "0" = day session, "1" = night session.
fn fetch_taifex(market: &str) -> Result<Vec<Contract>, String> {
    let body = format!(
        "{{\"MarketType\":\"{market}\",\"SymbolType\":\"F\",\"KindID\":\"1\",\"CID\":\"TXF\",\
         \"ExpireMonth\":\"\",\"RowSize\":\"全部\",\"PageNo\":\"\",\"SortColumn\":\"\",\"AscDesc\":\"A\"}}"
    );
    let resp = http_request(
        "POST",
        TAIFEX_URL,
        &[("User-Agent", UA), ("Content-Type", "application/json")],
        Some(&body),
        10,
    )?;
    let doc = json::parse(&resp)?;
    let list = doc
        .get("RtData")
        .and_then(|v| v.get("QuoteList"))
        .and_then(|v| v.as_array())
        .ok_or("TAIFEX: missing QuoteList")?;

    // The spot index (TXF-S / TXF-P) has no month code and is skipped.
    let contracts: Vec<Contract> = list
        .iter()
        .filter_map(|q| {
            let date = q.get("CDate")?.as_str()?.parse().ok()?;
            Some(Contract {
                month: contract_month(q.get("SymbolID")?.as_str()?, date)?,
                date,
                last: num(q.get("CLastPrice")),
                open: num(q.get("COpenPrice")),
            })
        })
        .collect();
    if contracts.is_empty() {
        return Err("TAIFEX: no TX contract".into());
    }
    Ok(contracts)
}

/// "一般" (regular day session) in CP950, as used by the TAIFEX daily CSV.
const SESSION_DAY_CP950: &[u8] = b"\xa4\x40\xaf\xeb";

/// Day-session 收盤價 of `month` on the last trading day before `before`, from the
/// TAIFEX daily report CSV (columns: 交易日期,契約,到期月份,開,高,低,收盤價,...,交易時段).
fn parse_daily_close(csv: &[u8], month: &str, before: u32) -> Option<f64> {
    csv.split(|&b| b == b'\n')
        .filter_map(|line| {
            let f: Vec<&[u8]> = line.split(|&b| b == b',').collect();
            if f.len() < 18 || f[17] != SESSION_DAY_CP950 {
                return None;
            }
            let text = |b: &[u8]| std::str::from_utf8(b).ok().map(str::trim).map(str::to_string);
            let date: u32 = text(f[0])?.replace('/', "").parse().ok()?;
            let ok = text(f[1])? == "TX" && text(f[2])? == month && date < before;
            ok.then_some((date, text(f[6])?.parse::<f64>().ok()?))
        })
        .max_by_key(|&(d, _)| d)
        .map(|(_, c)| c)
}

fn prev_close_cache_path() -> Option<std::path::PathBuf> {
    Some(config_dir()?.join("txf_close.json"))
}

/// Previous trading day's day-session close for the contract trading on `date`.
/// Downloaded once per trading day / contract and cached in txf_close.json.
fn prev_day_close(month: &str, date: u32) -> Result<f64, String> {
    static LAST_FAILURE: Mutex<Option<Instant>> = Mutex::new(None);

    let cached = prev_close_cache_path()
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|raw| json::parse(&raw).ok());
    if let Some(doc) = cached {
        let hit = doc.get("date").and_then(|v| v.as_i64()) == Some(date as i64)
            && doc.get("month").and_then(|v| v.as_str()) == Some(month);
        if let (true, Some(c)) = (hit, doc.get("close").and_then(|v| v.as_f64())) {
            return Ok(c);
        }
    }

    // Don't hammer the report endpoint every poll when it fails.
    let mut last_failure = LAST_FAILURE.lock().unwrap();
    if last_failure.is_some_and(|t| t.elapsed() < Duration::from_secs(300)) {
        return Err("TAIFEX daily report: waiting to retry".into());
    }

    let fmt = |d: u32| format!("{}/{:02}/{:02}", d / 10000, d / 100 % 100, d % 100);
    let form = format!(
        "down_type=1&commodity_id=TX&commodity_id2=&queryStartDate={}&queryEndDate={}",
        fmt(time_util::days_before(date, 14)),
        fmt(date)
    );
    let result = http_request_bytes(
        "POST",
        TAIFEX_DAILY_URL,
        &[("User-Agent", UA), ("Content-Type", "application/x-www-form-urlencoded")],
        Some(&form),
        15,
    )
    .and_then(|csv| {
        parse_daily_close(&csv, month, date).ok_or_else(|| format!("TAIFEX daily report: no {month} close before {date}"))
    });

    match result {
        Ok(close) => {
            *last_failure = None;
            if let Some(path) = prev_close_cache_path() {
                if let Some(parent) = path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = fs::write(
                    path,
                    format!("{{\"date\": {date}, \"month\": \"{month}\", \"close\": {close}}}\n"),
                );
            }
            Ok(close)
        }
        Err(e) => {
            *last_failure = Some(Instant::now());
            Err(e)
        }
    }
}

fn fetch_txf(night: bool) -> Result<Quote, String> {
    let day = fetch_taifex("0")?;

    if night {
        // Night: vs night open and vs the same contract's day-session close (last trade)
        let night = fetch_taifex("1")?;
        let n = &night[0];
        let day_close = day.iter().find(|c| c.month == n.month).and_then(|c| c.last);
        return Ok(Quote {
            last: n.last,
            open: n.open,
            prev: day_close,
        });
    }

    // Day: vs day open and vs the previous trading day's day-session close
    let d = &day[0];
    let prev = prev_day_close(&d.month, d.date)
        .map_err(|e| eprintln!("[tw-index] {e}"))
        .ok();
    Ok(Quote {
        last: d.last,
        open: d.open,
        prev,
    })
}

pub fn fetch(kind: FetchKind, codes: &[String], night: bool) -> Update {
    let mut up = Update {
        txf_night: night,
        ..Default::default()
    };
    let mut errors = Vec::new();

    if kind == FetchKind::All {
        match fetch_twse(codes) {
            Ok((taiex, stocks)) => {
                up.taiex = Some(taiex);
                up.stocks = Some(stocks);
            }
            Err(e) => errors.push(e),
        }
    }
    match fetch_txf(night) {
        Ok(q) => up.txf = Some(q),
        Err(e) => errors.push(e),
    }

    if !errors.is_empty() {
        let msg = errors.join(" | ");
        eprintln!("[tw-index] fetch error: {msg}");
        up.error = Some(msg);
    }
    up
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_codes() {
        assert_eq!(contract_month("TXFL6-F", 20261203).as_deref(), Some("202612"));
        assert_eq!(contract_month("TXFA7-M", 20261230).as_deref(), Some("202701"));
        assert_eq!(contract_month("TXF-S", 20261203), None);
    }

    #[test]
    fn daily_close_picks_day_session_of_contract() {
        let mut csv = Vec::new();
        let row = |date: &str, month: &str, close: &str, session: &[u8]| -> Vec<u8> {
            let mut r = format!("{date},TX,{month}  ,1,2,3,{close},0,0%,1,1,1,1,1,1,1,,").into_bytes();
            r.extend_from_slice(session);
            r.extend_from_slice(b",,\r\n");
            r
        };
        let night = b"\xbd\x4c\xab\xe1";
        csv.extend(b"header\r\n");
        csv.extend(row("2026/12/01", "202612", "41542", SESSION_DAY_CP950));
        csv.extend(row("2026/12/01", "202612", "41130", night));
        csv.extend(row("2026/12/02", "202612", "41159", SESSION_DAY_CP950));
        csv.extend(row("2026/12/02", "202701", "41300", SESSION_DAY_CP950));
        csv.extend(row("2026/12/02", "202612", "42279", night));
        csv.extend(row("2026/12/03", "202612", "41999", SESSION_DAY_CP950));
        assert_eq!(parse_daily_close(&csv, "202612", 20261203), Some(41159.0));
        assert_eq!(parse_daily_close(&csv, "202612", 20261204), Some(41999.0));
        assert_eq!(parse_daily_close(&csv, "202701", 20261203), Some(41300.0));
    }
}
