use super::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tokio::task::JoinSet;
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
        ("qbit_ignore_zero", "0".into()),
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
    ignore_zero_downloaded: bool,
    pub minutes: i64,
}
impl Settings {
    pub fn load(db: &Db) -> Result<Self> {
        Ok(Self {
            url: db.get("qbit_url")?.trim_end_matches('/').into(),
            user: db.get("qbit_user")?,
            pass: db.get("qbit_pass")?,
            enabled: matches!(db.get("qbit_enabled")?.as_str(), "1" | "true"),
            ignore_zero_downloaded: matches!(db.get("qbit_ignore_zero")?.as_str(), "1" | "true"),
            minutes: db.get("qbit_sync_minutes")?.parse().unwrap_or(15),
        })
    }
    pub fn view(&self, db: &Db) -> Result<V> {
        Ok(
            json!({"url":self.url,"username":self.user,"user":self.user,"enabled":self.enabled,"sync_minutes":self.minutes,"has_password":!self.pass.is_empty(),"last_sync":db.json("qbit_last_sync")?,"ignore_zero_downloaded":self.ignore_zero_downloaded}),
        )
    }
    pub fn apply(&mut self, v: &V) -> Result<()> {
        if let Some(url) = v["url"].as_str() {
            self.url = url.trim().trim_end_matches('/').into();
        }
        self.enabled = v["enabled"].as_bool().unwrap_or(self.enabled);
        if let Some(ignore) = v.get("ignore_zero_downloaded") {
            self.ignore_zero_downloaded =
                ignore.as_bool().ok_or_else(|| bad("Invalid 0B filter"))?;
        }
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
            (
                "qbit_ignore_zero",
                if self.ignore_zero_downloaded {
                    "1"
                } else {
                    "0"
                },
            ),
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
    state: String,
    completion_on: i64,
    added_on: i64,
    downloaded: i64,
}
fn time(t: i64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp(t, 0).filter(|_| t > 0)
}
impl Torrent {
    fn download(&self, ignore_zero: bool) -> Option<DateTime<Utc>> {
        if ignore_zero && self.downloaded <= 0 {
            return None;
        }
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
    seeding_count: usize,
    error_count: usize,
    last_completed: Option<DateTime<Utc>>,
    last_added: Option<DateTime<Utc>>,
    last_download: Option<DateTime<Utc>>,
    last_torrent_name: Option<String>,
}
impl Stats {
    fn observe(&mut self, t: &Torrent, ignore_zero: bool) {
        self.torrent_count += 1;
        match t.state.as_str() {
            "uploading" | "stalledUP" | "forcedUP" | "queuedUP" | "checkingUP" => {
                self.seeding_count += 1
            }
            "error" | "missingFiles" => self.error_count += 1,
            _ => {}
        }
        let added = time(t.added_on);
        let download = t.download(ignore_zero);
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
#[derive(Default)]
pub struct Runtime {
    session: Option<((String, String, String), reqwest::Client)>,
    hosts: HashMap<String, Vec<String>>,
}
async fn login(client: &reqwest::Client, set: &Settings, api: &str) -> Result<()> {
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
    Ok(())
}
async fn get(
    client: &reqwest::Client,
    set: &Settings,
    api: &str,
    path: &str,
) -> Result<reqwest::Response> {
    let url = format!("{api}/{path}");
    let r = client
        .get(&url)
        .send()
        .await
        .map_err(|_| upstream("qBittorrent request failed"))?;
    if matches!(r.status(), StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        login(client, set, api).await?;
        return response(client.get(url)).await;
    }
    if !r.status().is_success() {
        return Err(upstream("qBittorrent request failed"));
    }
    Ok(r)
}
async fn resolve(
    client: reqwest::Client,
    url: String,
    hash: String,
) -> Result<(String, Vec<String>)> {
    let items: Vec<V> = response(client.get(url).query(&[("hash", &hash)]))
        .await?
        .json()
        .await
        .map_err(|_| upstream("Invalid announce list"))?;
    let hosts = items
        .iter()
        .filter_map(|item| announce_host(s(&item["url"])))
        .collect::<BTreeSet<_>>();
    Ok((hash, hosts.into_iter().collect()))
}
async fn scan(a: &App, set: &Settings, cfg: &Config, test: bool) -> Result<Scan> {
    config::base(&set.url)?;
    let mut runtime = a.qbit.lock().await;
    let api = format!("{}/api/v2", set.url);
    let key = (set.url.clone(), set.user.clone(), set.pass.clone());
    let client = match &runtime.session {
        Some((old, client)) if *old == key => client.clone(),
        _ => {
            let client = client(true)?;
            login(&client, set, &api).await?;
            runtime.session = Some((key, client.clone()));
            runtime.hosts.clear();
            client
        }
    };
    let version = if test {
        get(&client, set, &api, "app/version")
            .await?
            .text()
            .await
            .map_err(|_| upstream("Version unavailable"))?
    } else {
        String::new()
    };
    let list: Vec<Torrent> = get(&client, set, &api, "torrents/info")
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
    let direct: Vec<_> = list.iter().map(|t| announce_host(&t.tracker)).collect();
    let missing: BTreeSet<_> = list
        .iter()
        .zip(&direct)
        .filter(|(t, h)| h.is_none() && !t.hash.is_empty() && !runtime.hosts.contains_key(&t.hash))
        .map(|(t, _)| t.hash.clone())
        .collect();
    let mut missing = missing.into_iter();
    let mut jobs = JoinSet::new();
    loop {
        while jobs.len() < 8 {
            let Some(hash) = missing.next() else { break };
            jobs.spawn(resolve(
                client.clone(),
                format!("{api}/torrents/trackers"),
                hash,
            ));
        }
        let Some(result) = jobs.join_next().await else {
            break;
        };
        let (hash, hosts) = result.map_err(|_| upstream("Announce lookup failed"))??;
        runtime.hosts.insert(hash, hosts);
    }
    for (t, h) in list.iter().zip(&direct) {
        let hosts = match h {
            Some(h) => std::slice::from_ref(h),
            None => runtime
                .hosts
                .get(&t.hash)
                .map(Vec::as_slice)
                .unwrap_or_default(),
        };
        for tr in &cfg.trackers {
            if tr.announce_urls.iter().any(|h| hosts.contains(h)) {
                out.linked
                    .entry(tr.id.clone())
                    .or_default()
                    .observe(t, set.ignore_zero_downloaded);
            }
        }
        for h in hosts {
            out.hosts
                .entry(h.clone())
                .or_default()
                .observe(t, set.ignore_zero_downloaded);
        }
    }
    if runtime.hosts.len() > 25_000 {
        runtime.hosts.clear();
    }
    Ok(out)
}
pub async fn test(a: &App, v: &V) -> Result<V> {
    let mut set = Settings::load(&a.db)?;
    set.apply(v)?;
    let scan = scan(a, &set, &a.config.read()?, true).await?;
    let mut result = json!({"ok":true,"version":scan.version.trim(),"torrent_count":scan.count,"announce_count":scan.hosts.len()});
    if v.get("ignore_zero_downloaded").is_some() || set.ignore_zero_downloaded {
        result["ignore_zero_downloaded"] = json!(set.ignore_zero_downloaded);
    }
    Ok(result)
}
pub async fn announces(a: &App) -> Result<V> {
    let cfg = a.config.read()?;
    let scan = scan(a, &Settings::load(&a.db)?, &cfg, false).await?;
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
        if linked.is_none()
            && let Some(t) = cfg.trackers.iter().find(|t| {
                import::same_site(&host, &t.host)
                    || t.extra_hosts.iter().any(|h| import::same_site(&host, h))
            })
        {
            row["suggested_tracker_id"] = json!(t.id);
            row["suggested_tracker_name"] = json!(t.name);
        }
        result.push(row);
    }
    Ok(V::Array(result))
}
async fn update(a: &App) -> Result<V> {
    let cfg = a.config.read()?;
    let mut scan = scan(a, &Settings::load(&a.db)?, &cfg, false).await?;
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
