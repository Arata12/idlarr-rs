use super::*;
use chrono::Timelike;
fn note(a: &App, cfg: &Config, job: &str, result: Result<String>) -> Result<V> {
    let ok = result.is_ok();
    let detail = result.unwrap_or_else(|e| e.1);
    let log = json!({"at":stamp(Utc::now(),cfg.tz),"ok":ok,"detail":detail});
    a.db.set(&format!("act_{job}"), &log.to_string())?;
    Ok(log)
}
pub async fn run_daily_check(a: &App, manual: bool) -> Result<V> {
    let _lock = a
        .check
        .try_lock()
        .map_err(|_| conflict("A check is already running"))?;
    let cfg = a.config.read()?;
    let day = Utc::now().with_timezone(&cfg.tz).date_naive();
    let today = day.to_string();
    if !manual && a.db.get("last_check")? == today {
        return Ok(V::Null);
    }
    if qbit::Settings::load(&a.db)?.enabled {
        let _ = qbit::sync(a).await;
    }
    let snapshot = a.db.backup(&a.backups, day, cfg.defaults.backup_keep);
    note(a, &cfg, "backup", snapshot)?;
    let rows = logic::statuses(a)?;
    let mut due = vec![];
    let mut held = 0;
    for r in &rows {
        let key = format!("alerted_{}", s(&r["id"]));
        if !yes(&r["alerting"]) {
            a.db.del(&key)?;
            continue;
        }
        if yes(&r["muted"]) {
            continue;
        }
        let prev = a.db.json(&key)?;
        if prev["state"] == r["state"]
            && !matches!(s(&r["state"]), "critical" | "expired" | "session")
            && s(&prev["on"])
                .parse::<NaiveDate>()
                .is_ok_and(|d| (day - d).num_days() < 7)
        {
            held += 1;
            continue;
        }
        due.push(r);
    }
    let result = if due.is_empty() {
        Ok(format!("Nothing due, {held} repeats held back"))
    } else {
        let mut body = due
            .iter()
            .map(|r| format!("{}: {}", logic::name(r), s(&r["reason"])))
            .collect::<Vec<_>>()
            .join("\n");
        if !cfg.defaults.status_url.is_empty() {
            body.push_str(&format!("\n\n{}", cfg.defaults.status_url));
        }
        let priority = if due.iter().any(|r| r["priority"] == "urgent") {
            "urgent"
        } else if due.iter().any(|r| r["priority"] == "high") {
            "high"
        } else {
            "default"
        };
        let title = if due.len() == 1 {
            format!("{} — {}", logic::name(due[0]), s(&due[0]["reason"]))
        } else {
            format!("{} trackers need attention", due.len())
        };
        let sent = notify::send(a, notify::urls(a)?, &title, &body, priority).await;
        if sent.delivered > 0 {
            for r in &due {
                a.db.set(
                    &format!("alerted_{}", s(&r["id"])),
                    &json!({"state":r["state"],"on":today}).to_string(),
                )?;
            }
        }
        sent.result()
            .map(|_| format!("{} alerts, {held} repeats held back", due.len()))
    };
    note(a, &cfg, "alert", result)?;
    a.db.set("last_check", &today)?;
    let log = note(
        a,
        &cfg,
        "check",
        Ok(format!(
            "{} trackers{}",
            rows.len(),
            if manual { ", by hand" } else { "" }
        )),
    )?;
    heartbeat(a, &cfg, &rows).await?;
    Ok(json!({"ok":true,"trackers":rows.len(),"ran_at":log}))
}
async fn heartbeat(a: &App, cfg: &Config, rows: &[V]) -> Result<()> {
    let every = cfg.defaults.alive_push_days;
    let local = Utc::now().with_timezone(&cfg.tz);
    if every <= 0
        || a.db
            .get("last_alive_push")?
            .parse::<DateTime<Utc>>()
            .is_ok_and(|t| {
                (local.date_naive() - t.with_timezone(&cfg.tz).date_naive()).num_days() < every
            })
    {
        return Ok(());
    }
    let mut soon = vec![];
    let mut muted = 0;
    let mut needs = 0;
    for row in rows {
        if yes(&row["muted"]) {
            muted += 1;
        } else if yes(&row["alerting"]) {
            needs += 1;
        }
        for step in row["schedule"].as_array().into_iter().flatten() {
            if let Some(n) = step["in_days"].as_i64()
                && (1..=every).contains(&n)
            {
                soon.push((n, logic::name(row), s(&step["rung"])));
            }
        }
    }
    soon.sort();
    let mut body = format!(
        "Idlarr is running. Watching {} trackers. {needs} need attention. {muted} muted.",
        rows.len()
    );
    for (n, name, rung) in soon.iter().take(4) {
        body.push_str(&format!("\n{name} {rung} in {n}d"));
    }
    let result = notify::send(a, notify::urls(a)?, "Idlarr still alive", &body, "default").await;
    if result.delivered > 0 {
        a.db.set("last_alive_push", &iso(Utc::now()))?;
    }
    note(a, cfg, "heartbeat", result.result().map(|_| "sent".into()))?;
    Ok(())
}
pub(crate) async fn tick(a: &App) -> Result<()> {
    let cfg = a.config.read()?;
    let now = Utc::now().with_timezone(&cfg.tz);
    if now.hour() >= cfg.defaults.check_hour {
        if a.db.get("last_check")? != now.date_naive().to_string() {
            run_daily_check(a, false).await?;
        } else if cfg.defaults.alive_push_days > 0
            && let Ok(_guard) = a.check.try_lock()
        {
            heartbeat(a, &cfg, &logic::statuses(a)?).await?;
        }
    }
    let q = qbit::Settings::load(&a.db)?;
    if q.enabled
        && s(&a.db.json("qbit_last_sync")?["at"])
            .parse::<DateTime<Utc>>()
            .ok()
            .is_none_or(|t| (Utc::now() - t).num_minutes() >= q.minutes)
    {
        qbit::sync(a).await?;
    }
    Ok(())
}
pub async fn run(a: App) {
    loop {
        if let Err(e) = tick(&a).await {
            eprintln!("Scheduler: {}", e.1);
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
}
