use super::*;
use sha2::{Digest, Sha256};
pub const STATES: [&str; 9] = [
    "expired", "session", "critical", "warn", "due", "unknown", "ok", "snoozed", "immune",
];
fn loop_path(t: &Tracker, v: &V) -> bool {
    config::http(&t.url).is_ok_and(|url| url.path() == s(&v["path"]))
}
fn event(db: &Db, id: &str, kind: &str) -> Result<(Option<DateTime<Utc>>, String)> {
    Ok(db
        .latest(id, kind)?
        .map(|(ts, src)| (Some(ts), src))
        .unwrap_or_default())
}
pub fn evaluate(db: &Db, cfg: &Config, t: &Tracker, now: DateTime<Utc>) -> Result<V> {
    let id = &t.id;
    let (auth, auth_src) = event(db, id, "auth")?;
    let (download, download_src) = event(db, id, "download")?;
    let (visit, _) = event(db, id, "visit")?;
    let local = |x: DateTime<Utc>| x.with_timezone(&cfg.tz).date_naive();
    let age = |x| (local(now) - local(x)).num_days();
    let dl_days = if t.download_days > 0 {
        t.download_days
    } else {
        t.inactivity_days
    };
    let login_left = auth.map(|x| t.inactivity_days - age(x));
    let dl_left = download.map(|x| dl_days - age(x));
    let mode = t.activity_mode.as_str();
    let use_download = match mode {
        "download" => true,
        "either" => dl_left > login_left || (dl_left == login_left && download > auth),
        "both" => dl_left.is_some() && (login_left.is_none() || dl_left < login_left),
        _ => false,
    };
    let (activity, src, limit) = if use_download {
        (download, download_src.as_str(), dl_days)
    } else {
        (auth, auth_src.as_str(), t.inactivity_days)
    };
    let (action, noun) = match mode {
        "either" => ("Log in or download something", "login or download"),
        "both" if activity.is_none() => ("Log in and download something", "login or download"),
        _ if use_download => ("Download something", "download"),
        _ => ("Log in", "login"),
    };
    let stats = db.json(&format!("qbit_stats_{id}"))?;
    let seeding = stats["seeding_count"].as_u64().unwrap_or(0);
    let snoozed = t
        .snooze_until
        .parse::<NaiveDate>()
        .is_ok_and(|d| d >= local(now));
    let check_seeding = !t.immune && !snoozed && t.min_seeding > 0;
    let exempt = check_seeding && seeding >= u64::from(t.min_seeding);
    let mut since = activity.map(age);
    let mut left = since.filter(|_| !t.immune && !exempt).map(|d| limit - d);
    let stale = t.activity_mode != "download"
        && !(t.activity_mode == "either" && download.is_some_and(|x| age(x) <= 3))
        && visit.is_some_and(|v| {
            age(v) <= 3 && auth.is_none_or(|a| (local(v) - local(a)).num_days() >= 3)
        });
    let mut blind = db.json(&format!("blind_{id}"))?;
    if s(&blind["sel"]) != t.auth_sel {
        blind = V::Null;
    }
    let due = (limit as f64 * t.alert_at_pct).ceil() as i64;
    let (mut state, mut priority, mut reason) = if t.immune {
        (
            "immune",
            None,
            fallback(t.immune_reason.clone(), "Exempt from inactivity pruning."),
        )
    } else if exempt {
        (
            "immune",
            None,
            format!("Seeding {seeding} torrents (min {}).", t.min_seeding),
        )
    } else if snoozed {
        (
            "snoozed",
            None,
            format!("Snoozed until {}.", t.snooze_until),
        )
    } else if let Some(days) = left {
        if stale {
            (
                "session",
                Some("high"),
                if blind.is_null() {
                    "Visited recently while logged out. Sign in again.".into()
                } else {
                    "Idlarr can't tell if you're signed in. Open the dashboard to check.".into()
                },
            )
        } else if days <= 0 {
            (
                "expired",
                Some("urgent"),
                format!(
                    "Inactivity limit passed {}d ago. May already be disabled.",
                    -days
                ),
            )
        } else if days <= 5 {
            (
                "critical",
                Some("urgent"),
                format!("{days}d left. {action} today."),
            )
        } else if days <= 14 {
            (
                "warn",
                Some("high"),
                format!("{days}d left. {action} soon."),
            )
        } else if since >= Some(due) {
            (
                "due",
                Some("default"),
                format!("{days}d left. {action} soon."),
            )
        } else {
            ("ok", None, format!("{days}d left."))
        }
    } else {
        (
            "unknown",
            None,
            format!("No {noun} ever recorded. {action} once or mark it manually."),
        )
    };
    if mode == "both" && auth.is_some() != download.is_some() && !t.immune && !exempt && !snoozed {
        let missing = if auth.is_none() {
            "No login ever recorded. Log in once or mark it manually."
        } else {
            "No download ever recorded. Download something once or mark it manually."
        };
        if state == "ok" {
            state = "unknown";
            left = None;
            since = None;
            reason = missing.into();
        } else {
            reason = format!("{reason} {missing}");
        }
    }
    if check_seeding && !exempt {
        let min = t.min_seeding;
        if matches!(state, "ok" | "unknown") {
            state = "warn";
            priority = Some("high");
            reason = format!("Seeding {seeding}/{min} torrents in qBittorrent. {reason}");
        } else {
            reason = format!("Seeding {seeding}/{min} torrents. {reason}");
        }
    }
    let label = if state != "session" {
        state
    } else if blind.is_null() {
        "logged out"
    } else {
        "can't tell"
    };
    let mute = format!("mute_{id}");
    let m = db.json(&mute)?;
    let muted = priority.is_some() && m["state"] == state;
    if !muted && !m.is_null() {
        db.del(&mute)?;
    }
    let mut schedule = vec![];
    if let (Some(left), Some(since)) = (left, since) {
        for (rung, days) in [
            ("due", due - since),
            ("warn", left - 14),
            ("critical", left - 5),
            ("expired", left),
        ] {
            let never = rung == "due" && days >= left - 14;
            schedule.push(json!({"rung":rung,"in_days":(!never).then_some(days),"never":never}));
        }
    }
    let mut veto = db.json(&format!("veto_{id}"))?;
    let is_loop = loop_path(t, &veto);
    if state == "immune"
        || (!is_loop
            && state != "session"
            && !veto.is_null()
            && db
                .observed(id)?
                .is_some_and(|a| age(a) <= t.inactivity_days))
    {
        veto = V::Null;
    }
    let mut row = json!(t);
    let details = json!({
        "state": state, "label": label, "priority": priority, "reason": reason,
        "days_left": left, "days_since": since, "last_visit": visit,
        "last_auth": auth, "auth_source": auth_src,
        "last_download": download, "download_source": download_src,
        "last_activity": activity, "activity_source": src,
        "effective_limit": limit,
        "qbit_torrent_count": stats["torrent_count"].as_u64().unwrap_or(0),
        "qbit_seeding_count": seeding,
        "qbit_error_count": stats["error_count"].as_u64().unwrap_or(0),
        "qbit_last_torrent": stats["last_torrent_name"],
        "blind": blind, "veto": veto, "veto_loop": is_loop,
        "muted": muted, "alerting": priority.is_some(),
        "schedule": schedule, "shown_as": null
    });
    if let V::Object(fields) = details {
        row.as_object_mut().unwrap().extend(fields);
    }
    Ok(row)
}
pub fn statuses(a: &App) -> Result<Vec<V>> {
    let cfg = a.config.read()?;
    let now = Utc::now();
    let hidden = |t: &Tracker| cfg.defaults.discreet_all || t.discreet;
    let total = cfg
        .trackers
        .iter()
        .filter(|t| hidden(t) && t.alias.trim().is_empty())
        .count();
    let mut n = 0;
    let mut rows = vec![];
    for t in &cfg.trackers {
        let mut r = evaluate(&a.db, &cfg, t, now)?;
        if hidden(t) {
            r["shown_as"] = if !t.alias.trim().is_empty() {
                json!(t.alias.trim())
            } else {
                n += 1;
                if total == 1 {
                    json!("Private tracker")
                } else {
                    json!(format!("Private tracker {n}"))
                }
            };
        }
        rows.push(r);
    }
    rows.sort_by_key(|r| {
        (
            STATES.iter().position(|s| r["state"] == *s),
            r["days_left"].as_i64().unwrap_or(i64::MAX),
        )
    });
    Ok(rows)
}
pub fn row(a: &App, id: &str) -> Result<V> {
    statuses(a)?
        .into_iter()
        .find(|r| r["id"] == id)
        .ok_or_else(missing)
}
pub fn name(r: &V) -> &str {
    r["shown_as"].as_str().unwrap_or(s(&r["name"]))
}
fn private_id(r: &V) -> V {
    json!(format!(
        "private-{}",
        &hex::encode(Sha256::digest(s(&r["id"])))[..10]
    ))
}
pub fn redact(r: &mut V) {
    if !r["shown_as"].is_null() {
        r["id"] = private_id(r);
        r["name"] = r["shown_as"].clone();
        for k in ["url", "host", "notes", "alias"] {
            r[k] = json!("");
        }
        r["extra_hosts"] = json!([]);
        r["announce_urls"] = json!([]);
        r["qbit_last_torrent"] = V::Null;
    }
}
pub fn summary(a: &App) -> Result<V> {
    let rows = statuses(a)?;
    let mut counts = json!({});
    for state in STATES {
        counts[state] = json!(rows.iter().filter(|r| r["state"] == state).count());
    }
    let brief = |r: &V| {
        let id = if r["shown_as"].is_null() {
            r["id"].clone()
        } else {
            private_id(r)
        };
        json!({"id":id,"name":name(r),"days_left":r["days_left"]})
    };
    let worst = rows.first().map(|r| {
        let mut v = brief(r);
        v["state"] = r["state"].clone();
        v
    });
    let soon = rows
        .iter()
        .filter(|r| r["state"] != "snoozed" && !r["days_left"].is_null())
        .min_by_key(|r| r["days_left"].as_i64())
        .map(brief);
    let last = a.db.get("last_check")?;
    Ok(
        json!({"trackers":rows.len(),"counts":counts,"needs_attention":rows.iter().filter(|r|yes(&r["alerting"])).count(),"worst":worst,"soonest_deadline":soon,"last_check":(!last.is_empty()).then_some(last),"version":a.version}),
    )
}
pub fn ping(a: &App, p: &V) -> Result<V> {
    let cfg = a.config.read()?;
    let id = s(&p["tracker"]).trim().to_ascii_lowercase();
    let kind = p["kind"].as_str().unwrap_or("auth");
    let now = Utc::now();
    if let Some(v) = p["v"].as_str() {
        a.db.set("script_seen", &v.chars().take(32).collect::<String>())?;
    }
    let t = match cfg.find(&id) {
        Ok(t) => t,
        Err(_) if matches!(kind, "veto" | "blind") => {
            return Ok(json!({"ok":true,"ignored":"unknown tracker"}));
        }
        Err(e) => return Err(e),
    };
    let mut res = json!({"ok":true,"tracker":id,"kind":kind,"authSel":t.auth_sel,"deduped":false});
    let blind = format!("blind_{id}");
    let veto = format!("veto_{id}");
    let path = s(&p["path"])
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .chars()
        .take(120)
        .collect::<String>();
    let at = stamp(now, cfg.tz);
    match kind {
        "blind" => {
            if yes(&p["login"]) {
                a.db.del(&blind)?;
                res["blind"] = json!(false);
            } else if s(&p["sel"]) != t.auth_sel {
                res["ignored"] = json!("outdated selector");
            } else {
                let mut cand = vec![];
                if t.auth_sel.is_empty() {
                    for sel in p["cand"].as_array().into_iter().flatten().take(12).map(s) {
                        if cand.len() < 3
                            && sel.len() <= 120
                            && config::selector(sel)
                            && !cand.contains(&sel)
                        {
                            cand.push(sel);
                        }
                    }
                }
                a.db.set(
                    &blind,
                    &json!({"cand":cand,"sel":t.auth_sel,"iso":iso(now),"path":path,"at":at})
                        .to_string(),
                )?;
                res["blind"] = json!(true);
            }
        }
        "veto" => {
            a.db.set(&veto, &json!({"path":path,"at":at}).to_string())?;
            res["veto"] = json!(true);
        }
        "auth" | "visit" => {
            if kind == "auth" {
                if !loop_path(t, &a.db.json(&veto)?) {
                    a.db.del(&veto)?;
                }
                a.db.del(&blind)?;
                if t.activity_mode != "download" {
                    a.db.del(&format!("mute_{id}"))?;
                }
            }
            res["deduped"] = json!(!a.db.record(&id, kind, now, "userscript", Some(a.dedupe))?);
        }
        _ => return Err(bad("Invalid ping kind")),
    }
    Ok(res)
}
pub fn answer(a: &App, id: &str, p: &V) -> Result<V> {
    let key = format!("blind_{id}");
    let b = a.db.json(&key)?;
    if b.is_null() || s(&b["sel"]) != a.config.read()?.find(id)?.auth_sel {
        return Err(conflict("No current question"));
    }
    match s(&p["answer"]) {
        "yes" => {
            let sel = if s(&b["sel"]).is_empty() {
                let pick = p.get("selector").unwrap_or(&b["cand"][0]);
                if !config::selector(s(pick))
                    || !b["cand"].as_array().is_some_and(|c| c.contains(pick))
                {
                    return Err(bad(
                        "Select a suggested element or enter a selector by hand",
                    ));
                }
                s(pick)
            } else {
                ""
            };
            a.config.edit(|doc| {
                config::entry(doc, id)?["auth_sel"] = json!(sel);
                Ok(())
            })?;
            if let Ok(ts) = s(&b["iso"]).parse::<DateTime<Utc>>()
                && ts <= Utc::now()
            {
                a.db.record(id, "auth", ts, "manual", Some(0))?;
            }
        }
        "no" => {}
        _ => return Err(bad("Answer yes or no")),
    }
    a.db.del(&key)?;
    row(a, id)
}
