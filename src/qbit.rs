use super::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use url::Url;

pub fn announce_host(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty()
        || raw.starts_with(['/', '?', '#'])
        || raw.starts_with("**")
        || raw.chars().any(char::is_whitespace)
    {
        return None;
    }
    let u = if raw.contains("://") {
        Url::parse(raw)
    } else {
        Url::parse(&format!("https://{raw}"))
    }
    .ok()?;
    if !matches!(u.scheme(), "http" | "https" | "udp" | "ws" | "wss") {
        return None;
    }
    let h = config::host(&u);
    (!h.is_empty()
        && h.chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_:[]".contains(c)))
    .then_some(h)
}
pub fn seed(db: &Db) -> Result<()> {
    let url = var("QBIT_URL");
    let c = db.0.lock().unwrap();
    for (k, v) in [
        (
            "qbit_url",
            if config::base(&url).is_ok() {
                url
            } else {
                String::new()
            },
        ),
        ("qbit_user", var("QBIT_USER")),
        ("qbit_pass", var("QBIT_PASS")),
        ("qbit_enabled", "0".into()),
        ("qbit_sync_minutes", "15".into()),
    ] {
        c.execute("INSERT OR IGNORE INTO state(k,v) VALUES(?,?)", [k, &v])?;
    }
    Ok(())
}
pub struct Settings {
    url: String,
    user: String,
    pass: String,
    pub enabled: bool,
    pub minutes: i64,
}
impl Settings {
    pub fn load(db: &Db) -> Result<Self> {
        Ok(Self {
            url: db.get("qbit_url")?.trim_end_matches('/').into(),
            user: db.get("qbit_user")?,
            pass: db.get("qbit_pass")?,
            enabled: matches!(db.get("qbit_enabled")?.as_str(), "1" | "true"),
            minutes: db.get("qbit_sync_minutes")?.parse().unwrap_or(15),
        })
    }
    pub fn view(&self, db: &Db) -> Result<V> {
        Ok(
            json!({"url":self.url,"username":self.user,"user":self.user,"enabled":self.enabled,"sync_minutes":self.minutes,"has_password":!self.pass.is_empty(),"last_sync":db.json("qbit_last_sync")?}),
        )
    }
    pub fn apply(&mut self, v: &V) -> Result<()> {
        if let Some(url) = v["url"].as_str() {
            self.url = url.trim().trim_end_matches('/').into();
        }
        self.enabled = v["enabled"].as_bool().unwrap_or(self.enabled);
        if !self.url.is_empty() || self.enabled {
            config::base(&self.url)?;
        }
        if let Some(name) = v["username"].as_str().or(v["user"].as_str()) {
            self.user = name.trim().into();
        }
        if yes(&v["clear_password"]) {
            self.pass.clear()
        } else if !s(&v["password"]).is_empty() {
            self.pass = s(&v["password"]).into();
        }
        if let Some(n) = v.get("sync_minutes") {
            self.minutes = n
                .as_i64()
                .filter(|x| (1..=525600).contains(x))
                .ok_or_else(|| bad("Invalid sync interval"))?;
        }
        Ok(())
    }
    pub fn save(&self, db: &Db) -> Result<()> {
        db.save(&[
            ("qbit_url", &self.url),
            ("qbit_user", &self.user),
            ("qbit_pass", &self.pass),
            ("qbit_enabled", if self.enabled { "1" } else { "0" }),
            ("qbit_sync_minutes", &self.minutes.to_string()),
        ])
    }
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Torrent {
    name: String,
    hash: String,
    tracker: String,
    completion_on: i64,
    added_on: i64,
    downloaded: i64,
}
fn time(t: i64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp(t, 0).filter(|_| t > 0)
}
impl Torrent {
    fn download(&self) -> Option<DateTime<Utc>> {
        time(self.completion_on).or_else(|| {
            if self.downloaded > 0 {
                time(self.added_on)
            } else {
                None
            }
        })
    }
}
#[derive(Default, Serialize)]
struct Stats {
    torrent_count: usize,
    last_completed: Option<DateTime<Utc>>,
    last_added: Option<DateTime<Utc>>,
    last_download: Option<DateTime<Utc>>,
    last_torrent_name: Option<String>,
}
impl Stats {
    fn observe(&mut self, t: &Torrent) {
        self.torrent_count += 1;
        let added = time(t.added_on);
        let download = t.download();
        if download > self.last_download
            || (download.is_none() && self.last_download.is_none() && added > self.last_added)
        {
            self.last_torrent_name = Some(if t.name.contains("://") {
                "[URL omitted]".into()
            } else {
                t.name.clone()
            });
        }
        self.last_added = self.last_added.max(added);
        self.last_completed = self.last_completed.max(time(t.completion_on));
        self.last_download = self.last_download.max(download);
    }
}
struct Scan {
    count: usize,
    hosts: BTreeMap<String, Stats>,
    linked: BTreeMap<String, Stats>,
    version: String,
}
async fn response(r: reqwest::RequestBuilder) -> Result<reqwest::Response> {
    r.send()
        .await
        .ok()
        .filter(|r| r.status().is_success())
        .ok_or_else(|| {
            upstream("qBittorrent request failed. Check the WebUI address and credentials.")
        })
}
async fn scan(set: &Settings, cfg: &Config, test: bool) -> Result<Scan> {
    config::base(&set.url)?;
    let client = client(true)?;
    let api = format!("{}/api/v2", set.url);
    if !set.user.is_empty() || !set.pass.is_empty() {
        let r = response(
            client
                .post(format!("{api}/auth/login"))
                .header("Referer", &set.url)
                .form(&[("username", &set.user), ("password", &set.pass)]),
        )
        .await?;
        if r.text().await.unwrap_or_default().trim() != "Ok." {
            return Err(upstream("qBittorrent login failed"));
        }
    }
    let version = if test {
        response(client.get(format!("{api}/app/version")))
            .await?
            .text()
            .await
            .map_err(|_| upstream("Version unavailable"))?
    } else {
        String::new()
    };
    let list: Vec<Torrent> = response(client.get(format!("{api}/torrents/info")))
        .await?
        .json()
        .await
        .map_err(|_| upstream("Invalid torrent list"))?;
    let mut out = Scan {
        count: list.len(),
        hosts: BTreeMap::new(),
        linked: BTreeMap::new(),
        version,
    };
    for t in list {
        let mut hosts = BTreeSet::new();
        if let Some(h) = announce_host(&t.tracker) {
            hosts.insert(h);
        } else if !t.hash.is_empty() {
            let trackers: Vec<V> = response(
                client
                    .get(format!("{api}/torrents/trackers"))
                    .query(&[("hash", &t.hash)]),
            )
            .await?
            .json()
            .await
            .map_err(|_| upstream("Invalid announce list"))?;
            for item in trackers {
                if let Some(h) = announce_host(s(&item["url"])) {
                    hosts.insert(h);
                }
            }
        }
        for tr in &cfg.trackers {
            if tr.announce_urls.iter().any(|h| hosts.contains(h)) {
                out.linked.entry(tr.id.clone()).or_default().observe(&t);
            }
        }
        for h in hosts {
            out.hosts.entry(h).or_default().observe(&t);
        }
    }
    Ok(out)
}
pub async fn test(a: &App, v: &V) -> Result<V> {
    let mut set = Settings::load(&a.db)?;
    set.apply(v)?;
    let scan = scan(&set, &a.config.read()?, true).await?;
    Ok(
        json!({"ok":true,"version":scan.version.trim(),"torrent_count":scan.count,"announce_count":scan.hosts.len()}),
    )
}
pub async fn announces(a: &App) -> Result<V> {
    let cfg = a.config.read()?;
    let scan = scan(&Settings::load(&a.db)?, &cfg, false).await?;
    let mut result = vec![];
    for (host, stats) in scan.hosts {
        let linked = cfg
            .trackers
            .iter()
            .find(|t| t.announce_urls.contains(&host));
        let mut row = json!(stats);
        row["announce_host"] = json!(host);
        row["sample_url"] = json!(host);
        row["matched_tracker_id"] = json!(linked.map(|t| &t.id));
        row["matched_tracker_name"] = json!(linked.map(|t| &t.name));
        result.push(row);
    }
    Ok(V::Array(result))
}
async fn update(a: &App) -> Result<V> {
    let cfg = a.config.read()?;
    let mut scan = scan(&Settings::load(&a.db)?, &cfg, false).await?;
    let mut updated = vec![];
    for t in &cfg.trackers {
        let stats = scan.linked.remove(&t.id).unwrap_or_default();
        if let Some(ts) = stats.last_download
            && a.db.record(&t.id, "download", ts, "qbittorrent", Some(0))?
        {
            updated.push(t.id.clone());
        }
        a.db.set(&format!("qbit_stats_{}", t.id), &json!(stats).to_string())?;
    }
    Ok(
        json!({"ok":true,"torrent_count":scan.count,"announce_count":scan.hosts.len(),"updated":updated,"updated_count":updated.len()}),
    )
}
pub async fn sync(a: &App) -> Result<V> {
    let _guard = a.sync.lock().await;
    let result = tokio::time::timeout(Duration::from_secs(180), update(a))
        .await
        .unwrap_or_else(|_| Err(upstream("qBittorrent sync timed out")));
    let mut status = match &result {
        Ok(v) => v.clone(),
        Err(e) => json!({"ok":false,"detail":e.1}),
    };
    status["at"] = json!(iso(Utc::now()));
    a.db.set("qbit_last_sync", &status.to_string())?;
    result
}
pub fn import(a: &App, v: &V) -> Result<V> {
    let entries = v
        .get("entries")
        .or(v.get("trackers"))
        .or(v.get("items"))
        .unwrap_or(v);
    let list = entries
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(entries));
    if list.is_empty() {
        return Err(bad("Select at least one host"));
    }
    a.config.edit(|doc| apply_import(doc, list))
}
fn apply_import(doc: &mut V, list: &[V]) -> Result<V> {
    let mut added = vec![];
    let mut linked = vec![];
    for item in list {
        let mut hosts = vec![];
        for raw in item["announce_urls"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(item.get("announce_host"))
            .chain(item.get("announce_url"))
        {
            let host = announce_host(s(raw)).ok_or_else(|| bad("Invalid announce host"))?;
            if !hosts.contains(&host) {
                hosts.push(host);
            }
        }
        if hosts.is_empty() {
            return Err(bad("Choose an announce host"));
        }
        let id = s(&item["link_tracker_id"]);
        if !id.is_empty() {
            let t = config::entry(doc, id)?;
            if t["announce_urls"].is_null() {
                t["announce_urls"] = json!([]);
            }
            let urls = t["announce_urls"].as_array_mut().unwrap();
            for h in hosts {
                if !urls.contains(&json!(h)) {
                    urls.push(json!(h));
                }
            }
            if let Some(mode) = item.get("activity_mode") {
                t["activity_mode"] = mode.clone();
            }
            linked.push(id);
        } else {
            let mut entry = json!({
               "name":fallback(s(&item["name"]).into(),&hosts[0]),
               "announce_urls":hosts,
               "activity_mode":"download",
               "inactivity_days":30
            });
            for field in ["id", "name", "url", "activity_mode", "inactivity_days"] {
                if let Some(x) = item.get(field) {
                    entry[field] = x.clone();
                }
            }
            added.push(config::add(doc, entry)?);
        }
    }
    Ok(json!({"ok":true,"added":added,"linked":linked}))
}
