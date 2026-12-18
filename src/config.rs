use super::*;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, io::Write, time::SystemTime};
use url::Url;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Defaults {
    pub inactivity_days: i64,
    pub alert_at_pct: f64,
    pub timezone: String,
    pub check_hour: u32,
    pub alive_push_days: i64,
    pub backup_keep: u32,
    pub theme: String,
    pub status_url: String,
    pub discreet_all: bool,
}
impl Default for Defaults {
    fn default() -> Self {
        Self {
            inactivity_days: 30,
            alert_at_pct: 0.65,
            timezone: "UTC".into(),
            check_hour: 9,
            alive_push_days: 0,
            backup_keep: 14,
            theme: "slate".into(),
            status_url: String::new(),
            discreet_all: false,
        }
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Tracker {
    pub id: String,
    pub name: String,
    pub url: String,
    pub host: String,
    pub extra_hosts: Vec<String>,
    pub inactivity_days: i64,
    pub download_days: i64,
    pub min_seeding: u32,
    pub verified: bool,
    pub immune: bool,
    pub immune_reason: String,
    pub snooze_until: String,
    pub alert_at_pct: f64,
    pub notes: String,
    pub software: String,
    pub auth_sel: String,
    pub discreet: bool,
    pub alias: String,
    pub announce_urls: Vec<String>,
    pub activity_mode: String,
}
#[derive(Clone)]
pub struct Config {
    pub defaults: Defaults,
    pub trackers: Vec<Tracker>,
    pub tz: chrono_tz::Tz,
}
pub fn http(raw: &str) -> Result<Url> {
    let u = Url::parse(raw).map_err(|_| bad("Invalid URL"))?;
    if !matches!(u.scheme(), "http" | "https")
        || !u.username().is_empty()
        || u.password().is_some()
        || raw.chars().any(char::is_control)
    {
        return Err(bad("Use an HTTP or HTTPS URL without credentials"));
    }
    Ok(u)
}
pub fn base(raw: &str) -> Result<()> {
    let u = http(raw)?;
    if u.query().is_some() || u.fragment().is_some() {
        return Err(bad("Use a base URL without query or fragment"));
    }
    Ok(())
}
pub fn slug(name: &str) -> String {
    name.to_ascii_lowercase()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(40)
        .collect()
}
pub fn host(u: &Url) -> String {
    u.host_str()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .trim_end_matches('.')
        .trim_start_matches("www.")
        .to_owned()
}
fn hostname(raw: &str) -> Result<String> {
    if raw.contains(['/', '@', '?', '#', '\\', '*', ':']) || raw.chars().any(char::is_whitespace) {
        return Err(bad("Enter a hostname without scheme, port or path"));
    }
    let h = host(&http(&format!("https://{raw}"))?);
    if h.is_empty() || h.contains('*') {
        return Err(bad("Invalid hostname"));
    }
    Ok(h)
}
pub fn selector(sel: &str) -> bool {
    const BROAD: &str = "* :root html head body div span a p main header nav footer section article aside ul ol li img button input form table tr td svg script";
    !sel.trim().is_empty()
        && sel.len() <= 200
        && !sel.chars().any(char::is_control)
        && !BROAD
            .split_whitespace()
            .any(|b| b.eq_ignore_ascii_case(sel.trim()))
}
fn limits(days: i64, pct: f64) -> Result<()> {
    if !(1..=3650).contains(&days) || !(0.4..=0.95).contains(&pct) {
        return Err(bad("Limit must be 1–3650 days and alert threshold 40–95%"));
    }
    Ok(())
}
impl Config {
    pub fn find(&self, id: &str) -> Result<&Tracker> {
        self.trackers
            .iter()
            .find(|t| t.id == id)
            .ok_or_else(missing)
    }
    fn validate(raw: &mut V) -> Result<Self> {
        if !raw.is_object() || raw.get("trackers").is_none() {
            return Err(bad("Expected a mapping with trackers"));
        }
        if raw["defaults"].is_null() {
            raw["defaults"] = json!({});
        }
        if !raw["defaults"].is_object() {
            return Err(bad("defaults must be a mapping"));
        }
        let d: Defaults =
            serde_json::from_value(raw["defaults"].clone()).map_err(|_| bad("Invalid defaults"))?;
        limits(d.inactivity_days, d.alert_at_pct)?;
        if !d.status_url.is_empty() {
            base(&d.status_url)?;
        }
        let tz = d.timezone.parse().map_err(|_| bad("Unknown timezone"))?;
        if !matches!(
            d.theme.as_str(),
            "slate" | "vitals" | "paper" | "nocturne" | "contrast"
        ) || d.check_hour > 23
            || !(0..=90).contains(&d.alive_push_days)
            || d.backup_keep > 365
        {
            return Err(bad("Invalid theme, hour, heartbeat interval or retention"));
        }
        let mut ids = HashSet::new();
        let mut trackers = vec![];
        if raw["trackers"].is_null() {
            raw["trackers"] = json!([]);
        }
        for item in raw["trackers"]
            .as_array_mut()
            .ok_or_else(|| bad("trackers must be a list"))?
        {
            if !item.is_object() {
                return Err(bad("Each tracker must be a mapping"));
            }
            let mut t: Tracker = serde_json::from_value(item.clone())
                .map_err(|_| bad("Invalid tracker field type"))?;
            if t.id.is_empty()
                || t.id.len() > 40
                || !t.id.as_bytes()[0].is_ascii_alphanumeric()
                || !t
                    .id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
                || !ids.insert(t.id.clone())
            {
                return Err(bad("Invalid or duplicate tracker ID"));
            }
            if t.name.is_empty() {
                t.name = t.id.clone();
            }
            if !t.url.is_empty() {
                let u = http(&t.url)?;
                if t.host.is_empty() {
                    t.host = host(&u);
                }
            }
            if !t.host.is_empty() {
                t.host = hostname(&t.host)?;
            }
            let mut mirrors = vec![];
            for raw in &t.extra_hosts {
                let h = hostname(raw)?;
                if h != t.host && !mirrors.contains(&h) {
                    mirrors.push(h);
                }
            }
            t.extra_hosts = mirrors;
            if item.get("inactivity_days").is_none() {
                t.inactivity_days = d.inactivity_days;
            }
            if item.get("alert_at_pct").is_none() {
                t.alert_at_pct = d.alert_at_pct;
            }
            limits(t.inactivity_days, t.alert_at_pct)?;
            if !(0..=3650).contains(&t.download_days) || t.min_seeding > 100_000 {
                return Err(bad(
                    "Download limit must be 0–3650 and min seeding 0–100000",
                ));
            }
            if item.get("activity_mode").is_none() {
                t.activity_mode = "login".into();
            }
            if !matches!(
                t.activity_mode.as_str(),
                "login" | "download" | "either" | "both"
            ) {
                return Err(bad("Choose login, download, either or both"));
            }
            if !t.snooze_until.is_empty() {
                t.snooze_until
                    .parse::<NaiveDate>()
                    .map_err(|_| bad("Invalid snooze date"))?;
            }
            if !t.auth_sel.is_empty() && !selector(&t.auth_sel) {
                return Err(bad("Invalid or overly broad selector"));
            }
            let mut hosts = vec![];
            for entry in &t.announce_urls {
                let h =
                    qbit::announce_host(entry).ok_or_else(|| bad("Invalid announce hostname"))?;
                if !hosts.contains(&h) {
                    hosts.push(h);
                }
            }
            if hosts != t.announce_urls {
                item["announce_urls"] = json!(hosts);
                t.announce_urls = hosts;
            }
            trackers.push(t);
        }
        Ok(Self {
            defaults: d,
            trackers,
            tz,
        })
    }
}
pub fn add(doc: &mut V, mut entry: V) -> Result<String> {
    let name = s(&entry["name"]).trim().to_owned();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(bad("Name must be 1–80 characters"));
    }
    let id = fallback(s(&entry["id"]).trim().to_ascii_lowercase(), &slug(&name));
    let entries = doc["trackers"].as_array_mut().unwrap();
    if entries.iter().any(|t| t["id"] == id) {
        return Err(conflict("Tracker ID already configured"));
    }
    entry["id"] = json!(id);
    entry["name"] = json!(name);
    entries.push(entry);
    Ok(id)
}
pub fn entry<'a>(doc: &'a mut V, id: &str) -> Result<&'a mut V> {
    doc["trackers"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|t| t["id"] == id)
        .ok_or_else(missing)
}

struct Cached {
    time: SystemTime,
    doc: V,
    cfg: Config,
    body: String,
}
pub struct Store {
    path: PathBuf,
    cache: Mutex<Option<Cached>>,
}
impl Store {
    pub fn open(path: PathBuf) -> Result<Self> {
        let store = Self {
            path,
            cache: Mutex::new(None),
        };
        if !store.path.try_exists()? {
            let d = Defaults {
                timezone: var("TZ")
                    .parse::<chrono_tz::Tz>()
                    .unwrap_or(chrono_tz::UTC)
                    .to_string(),
                status_url: var("STATUS_URL").trim_end_matches('/').into(),
                backup_keep: var("IDLARR_BACKUP_KEEP").parse().unwrap_or(14),
                ..Default::default()
            };
            let mut doc = json!({"defaults":d,"trackers":[]});
            Config::validate(&mut doc)?;
            store.write(&yaml(&doc)?)?;
        }
        store.read()?;
        let url = var("STATUS_URL");
        let keep = var("IDLARR_BACKUP_KEEP").parse::<u32>().ok();
        if !url.is_empty() || keep.is_some() {
            store.edit(|doc| {
                let d = &mut doc["defaults"];
                if d.get("status_url").is_none() && !url.is_empty() {
                    d["status_url"] = json!(url.trim_end_matches('/'));
                }
                if d.get("backup_keep").is_none()
                    && let Some(n) = keep
                {
                    d["backup_keep"] = json!(n);
                }
                Ok(())
            })?;
        }
        Ok(store)
    }
    fn write(&self, body: &str) -> Result<()> {
        let tmp = self.path.with_extension("yml.tmp");
        let mut f = db::private(&tmp)?;
        f.set_len(0)?;
        f.write_all(body.as_bytes())?;
        f.sync_all()?;
        fs::rename(tmp, &self.path)?;
        Ok(())
    }
    fn load<'a>(&self, cache: &'a mut Option<Cached>) -> Result<&'a Cached> {
        let time = fs::metadata(&self.path)?.modified()?;
        if cache.as_ref().is_none_or(|c| c.time != time) {
            let body = fs::read_to_string(&self.path)?;
            let (doc, cfg, clean) = parse(&body)?;
            if body != clean {
                self.write(&clean)?;
            }
            *cache = Some(Cached {
                time,
                doc,
                cfg,
                body: clean,
            });
        }
        Ok(cache.as_ref().unwrap())
    }
    pub fn read(&self) -> Result<Config> {
        Ok(self.load(&mut self.cache.lock().unwrap())?.cfg.clone())
    }
    pub fn download(&self) -> Result<String> {
        Ok(self.load(&mut self.cache.lock().unwrap())?.body.clone())
    }
    pub fn edit<T>(&self, action: impl FnOnce(&mut V) -> Result<T>) -> Result<T> {
        let mut lock = self.cache.lock().unwrap();
        let old = self.load(&mut lock)?;
        let mut doc = old.doc.clone();
        let result = action(&mut doc)?;
        let cfg = Config::validate(&mut doc)?;
        for (i, t) in cfg.trackers.iter().enumerate() {
            let entry = &mut doc["trackers"][i];
            if entry.get("extra_hosts").is_some()
                && entry["extra_hosts"] != old.doc["trackers"][i]["extra_hosts"]
            {
                entry["extra_hosts"] = json!(t.extra_hosts);
            }
        }
        if doc != old.doc {
            self.write(&render_edit(old, &doc)?)?;
            *lock = None;
        }
        Ok(result)
    }
    pub fn restore(&self, body: &str) -> Result<V> {
        if body.len() > 1_000_000 {
            return Err(bad("Config too large"));
        }
        let (_, cfg, clean) = parse(body)?;
        let mut lock = self.cache.lock().unwrap();
        let old = self.load(&mut lock)?;
        let backup = self
            .path
            .with_extension(format!("yml.{}.bak", Utc::now().format("%Y%m%d-%H%M%S-%f")));
        db::private(&backup)?.write_all(old.body.as_bytes())?;
        self.write(&clean)?;
        let before = old.cfg.trackers.len();
        *lock = None;
        Ok(
            json!({"before":before,"after":cfg.trackers.len(),"backup":backup.file_name().unwrap().to_string_lossy()}),
        )
    }
}
fn yaml(doc: &V) -> Result<String> {
    serde_yaml::to_string(doc).map_err(|_| bad("Cannot serialize config"))
}
fn parse(body: &str) -> Result<(V, Config, String)> {
    let mut doc: V = serde_yaml::from_str(body).map_err(|_| bad("Invalid YAML"))?;
    let original = doc.clone();
    let cfg = Config::validate(&mut doc)?;
    let clean = if doc["trackers"] != original["trackers"] && !original["trackers"].is_null() {
        yaml(&doc)?
    } else {
        body.to_owned()
    };
    Ok((doc, cfg, clean))
}

// Preserve hand-written block YAML and comments for ordinary edits. Accept a
// line edit only after parsing it back and comparing the entire document.
fn render_edit(old: &Cached, new: &V) -> Result<String> {
    if let Some(text) = patch_blocks(old, new)
        && let Ok((doc, _, body)) = parse(&text)
        && doc == *new
    {
        return Ok(body);
    }
    yaml(new)
}
fn patch_blocks(old: &Cached, new: &V) -> Option<String> {
    let mut lines = old.body.lines().map(str::to_owned).collect::<Vec<_>>();
    let start = lines.iter().position(|l| l.starts_with("trackers:"))?;
    let end = (start + 1..lines.len())
        .find(|i| {
            let l = &lines[*i];
            !l.is_empty() && !l.starts_with([' ', '#', '-'])
        })
        .unwrap_or(lines.len());
    let previous = old.doc["trackers"].as_array()?;
    let next = new["trackers"].as_array()?;
    let mut starts = vec![];
    let mut indent = None;
    for (i, line) in lines.iter().enumerate().take(end).skip(start + 1) {
        let trimmed = line.trim_start();
        let n = line.len() - trimmed.len();
        if trimmed.starts_with("- ") && n == *indent.get_or_insert(n) {
            starts.push(i);
        }
    }
    if starts.len() != previous.len() {
        return None;
    }
    let pad = " ".repeat(indent.unwrap_or(2));
    let mut block = vec![];
    for t in next {
        if let Some(i) = previous.iter().position(|p| p["id"] == t["id"]) {
            let mut chunk = lines[starts[i]..starts.get(i + 1).copied().unwrap_or(end)].to_vec();
            patch_fields(&mut chunk, &previous[i], t, &format!("{pad}  "))?;
            block.extend(chunk);
        } else {
            block.push(format!("{pad}- id: {}", t["id"]));
            for (k, v) in t.as_object()? {
                if k != "id" {
                    block.push(format!("{pad}  {k}: {v}"));
                }
            }
        }
    }
    if next.is_empty() != previous.is_empty() {
        let comment = lines[start]
            .split_once('#')
            .map(|(_, c)| format!(" #{c}"))
            .unwrap_or_default();
        lines[start] = format!(
            "trackers:{}{}",
            if next.is_empty() { " []" } else { "" },
            comment
        );
    }
    lines.splice(starts.first().copied().unwrap_or(end)..end, block);
    if old.doc["defaults"] != new["defaults"] {
        let i = lines.iter().position(|l| l.starts_with("defaults:"))?;
        let j = (i + 1..lines.len())
            .find(|n| !lines[*n].is_empty() && !lines[*n].starts_with([' ', '#']))
            .unwrap_or(lines.len());
        let mut chunk = lines[i + 1..j].to_vec();
        patch_fields(&mut chunk, &old.doc["defaults"], &new["defaults"], "  ")?;
        lines.splice(i + 1..j, chunk);
    }
    Some(lines.join("\n") + "\n")
}
fn patch_fields(lines: &mut Vec<String>, old: &V, new: &V, pad: &str) -> Option<()> {
    for (k, v) in new.as_object()? {
        if old.get(k) == Some(v) {
            continue;
        }
        let prefix = format!("{pad}{k}:");
        if let Some(i) = lines.iter().position(|l| l.starts_with(&prefix)) {
            if old[k].is_array() && lines[i][prefix.len()..].trim().is_empty() {
                while lines
                    .get(i + 1)
                    .is_some_and(|l| l.starts_with(pad) && l.trim_start().starts_with("- "))
                {
                    lines.remove(i + 1);
                }
            }
            let line = &mut lines[i];
            let suffix = line
                .split_once(" #")
                .filter(|(before, _)| !before.contains(['\'', '"']))
                .map(|(_, c)| format!(" #{c}"))
                .unwrap_or_default();
            *line = format!("{prefix} {v}{suffix}");
        } else {
            lines.push(format!("{prefix} {v}"));
        }
    }
    Some(())
}
