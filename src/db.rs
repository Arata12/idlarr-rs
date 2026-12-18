use super::*;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};

pub struct Db(pub Mutex<Connection>);
pub type Event = (DateTime<Utc>, String);
pub enum History {
    List,
    UndoManual,
    UndoAny,
}
pub fn private(path: &Path) -> Result<fs::File> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let f = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    f.set_permissions(fs::Permissions::from_mode(0o600))?;
    Ok(f)
}
impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        private(path)?;
        let c = Connection::open(path)?;
        c.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=5000;",
        )?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS events (id INTEGER PRIMARY KEY AUTOINCREMENT,tracker_id TEXT NOT NULL,kind TEXT NOT NULL,ts TEXT NOT NULL,source TEXT DEFAULT '');
 CREATE INDEX IF NOT EXISTS idx_events_lookup ON events(tracker_id,kind,ts DESC);
 CREATE TABLE IF NOT EXISTS state(k TEXT PRIMARY KEY,v TEXT);")?;
        Ok(Self(Mutex::new(c)))
    }
    pub fn get(&self, k: &str) -> Result<String> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .query_row("SELECT v FROM state WHERE k=?", [k], |r| r.get(0))
            .optional()?
            .unwrap_or_default())
    }
    pub fn json(&self, k: &str) -> Result<V> {
        Ok(serde_json::from_str(&self.get(k)?).unwrap_or_default())
    }
    pub fn set(&self, k: &str, v: &str) -> Result<()> {
        self.0
            .lock()
            .unwrap()
            .execute("INSERT OR REPLACE INTO state VALUES(?,?)", [k, v])?;
        Ok(())
    }
    pub fn save(&self, items: &[(&str, &str)]) -> Result<()> {
        let mut c = self.0.lock().unwrap();
        let tx = c.transaction()?;
        for (k, v) in items {
            tx.execute("INSERT OR REPLACE INTO state VALUES(?,?)", [k, v])?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn del(&self, k: &str) -> Result<()> {
        self.0
            .lock()
            .unwrap()
            .execute("DELETE FROM state WHERE k=?", [k])?;
        Ok(())
    }
    pub fn latest(&self, id: &str, kind: &str) -> Result<Option<Event>> {
        latest(&self.0.lock().unwrap(), id, kind)
    }
    pub fn record(
        &self,
        id: &str,
        kind: &str,
        t: DateTime<Utc>,
        src: &str,
        dedupe: Option<i64>,
    ) -> Result<bool> {
        let c = self.0.lock().unwrap();
        if let Some(hours) = dedupe
            && let Some((last, _)) = latest(&c, id, kind)?
            && (t <= last || (t - last).num_hours() < hours)
        {
            return Ok(false);
        }
        c.execute(
            "INSERT INTO events(tracker_id,kind,ts,source) VALUES(?,?,?,?)",
            params![id, kind, iso(t), src],
        )?;
        Ok(true)
    }
    pub fn history(
        &self,
        id: &str,
        limit: i64,
        tz: chrono_tz::Tz,
        mode: History,
    ) -> Result<Vec<V>> {
        let c = self.0.lock().unwrap();
        let mut q = c.prepare("SELECT id,ts,kind,coalesce(source,'') FROM events
            WHERE tracker_id=? AND kind IN ('auth','download') AND (? OR coalesce(source,'')='manual')
            ORDER BY ts DESC,id DESC LIMIT ?")?;
        let mut rows = q.query(params![
            id,
            !matches!(mode, History::UndoManual),
            limit.clamp(1, 25)
        ])?;
        let mut out = vec![];
        while let Some(r) = rows.next()? {
            let ts: String = r.get(1)?;
            let t = ts
                .parse::<DateTime<Utc>>()
                .map_err(|_| bad("Invalid event time"))?
                .with_timezone(&tz);
            out.push(json!({"ts":ts,"kind":r.get::<_,String>(2)?,"source":r.get::<_,String>(3)?,"date":t.format("%Y-%m-%d").to_string(),"time":t.format("%H:%M").to_string()}));
            if !matches!(mode, History::List) {
                c.execute("DELETE FROM events WHERE id=?", [r.get::<_, i64>(0)?])?;
                break;
            }
        }
        Ok(out)
    }
    pub fn backup(&self, dir: &Path, day: NaiveDate, keep: u32) -> Result<String> {
        if keep == 0 {
            return Ok("disabled".into());
        }
        let name = format!("idlarr-{day}.db");
        let tmp = dir.join(format!(".{name}.tmp"));
        private(&tmp)?;
        self.0.lock().unwrap().backup("main", &tmp, None)?;
        fs::rename(tmp, dir.join(&name))?;
        for (date, p) in snapshots(dir)? {
            if (day - date).num_days() >= i64::from(keep) {
                fs::remove_file(p)?;
            }
        }
        Ok(name)
    }
}
fn latest(c: &Connection, id: &str, kind: &str) -> Result<Option<Event>> {
    let row:Option<(String,String)>=c.query_row("SELECT ts,coalesce(source,'') FROM events WHERE tracker_id=? AND kind=? ORDER BY ts DESC,id DESC LIMIT 1",[id,kind],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    row.map(|(t, src)| Ok((t.parse().map_err(|_| bad("Invalid event timestamp"))?, src)))
        .transpose()
}
fn snapshots(dir: &Path) -> Result<Vec<(NaiveDate, PathBuf)>> {
    let mut files = vec![];
    if dir.exists() {
        for entry in fs::read_dir(dir)? {
            let e = entry?;
            if e.file_type()?.is_file()
                && let Ok(d) = NaiveDate::parse_from_str(
                    &e.file_name().to_string_lossy(),
                    "idlarr-%Y-%m-%d.db",
                )
            {
                files.push((d, e.path()));
            }
        }
    }
    Ok(files)
}
pub fn secure_backups(dir: &Path) -> Result<()> {
    for (_, p) in snapshots(dir)? {
        fs::set_permissions(p, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}
impl Db {
    pub fn observed(&self, id: &str) -> Result<Option<DateTime<Utc>>> {
        let ts:Option<String>=self.0.lock().unwrap().query_row("SELECT max(ts) FROM events WHERE tracker_id=? AND kind='auth' AND coalesce(source,'')!='manual'",[id],|r|r.get(0))?;
        Ok(ts.and_then(|t| t.parse().ok()))
    }
}
