use std::env;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Location {
    Home,
    Work,
}

impl Location {
    pub fn as_str(self) -> &'static str {
        match self {
            Location::Home => "home",
            Location::Work => "work",
        }
    }
}

pub const MAX_CODES: usize = 12;

#[derive(Debug, Clone)]
pub struct AppConfig {
    /// None until the window has been placed once; then the window starts centered.
    pub pos: Option<(i32, i32)>,
    pub location: Location,
    /// Integer pixel scale for the bitmap UI (1 or 2)
    pub scale: i32,
    pub codes: Vec<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            pos: None,
            location: Location::Work,
            scale: 1,
            codes: vec!["0050".to_string()],
        }
    }
}

pub fn config_dir() -> Option<PathBuf> {
    let base = env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var("HOME").ok().map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("tw-index"))
}

fn config_path() -> Option<PathBuf> {
    Some(config_dir()?.join("config.json"))
}

/// Stock codes are 4–6 ASCII digits/letters (e.g. 2330, 00878, 00631L).
pub fn normalize_code(raw: &str) -> Option<String> {
    let code = raw.trim().to_ascii_uppercase();
    let ok = (4..=6).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_alphanumeric());
    ok.then_some(code)
}

pub fn load_config() -> AppConfig {
    let mut cfg = AppConfig::default();
    let Some(path) = config_path() else {
        return cfg;
    };
    let Ok(raw) = fs::read_to_string(&path) else {
        return cfg;
    };
    let Ok(doc) = crate::json::parse(&raw) else {
        return cfg;
    };

    let x = doc.get("x").and_then(|v| v.as_i64());
    let y = doc.get("y").and_then(|v| v.as_i64());
    if let (Some(x), Some(y)) = (x, y) {
        cfg.pos = Some((x as i32, y as i32));
    }
    if doc.get("location").and_then(|v| v.as_str()) == Some("home") {
        cfg.location = Location::Home;
    }
    if let Some(s) = doc.get("scale").and_then(|v| v.as_i64()) {
        cfg.scale = s.clamp(1, 2) as i32;
    }
    if let Some(arr) = doc.get("codes").and_then(|v| v.as_array()) {
        cfg.codes.clear();
        for item in arr {
            if let Some(code) = item.as_str().and_then(normalize_code) {
                if !cfg.codes.contains(&code) && cfg.codes.len() < MAX_CODES {
                    cfg.codes.push(code);
                }
            }
        }
    }

    cfg
}

pub fn save_config(cfg: &AppConfig) {
    let Some(path) = config_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let pos = match cfg.pos {
        Some((x, y)) => format!("  \"x\": {x},\n  \"y\": {y},\n"),
        None => String::new(),
    };
    let codes: Vec<String> = cfg.codes.iter().map(|c| format!("\"{c}\"")).collect();
    let json_str = format!(
        "{{\n{pos}  \"location\": \"{}\",\n  \"scale\": {},\n  \"codes\": [{}]\n}}\n",
        cfg.location.as_str(),
        cfg.scale,
        codes.join(", ")
    );
    let _ = fs::write(path, json_str);
}
