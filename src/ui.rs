use super::*;
use axum::{extract::State, response::Html};
use chrono::Timelike;
use regex::Regex;
use std::{collections::HashMap, fmt::Write, sync::LazyLock};
const THEMES: &str = include_str!("../templates/themes.json");
fn esc(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn palette(cfg: &Config) -> String {
    let data: V = serde_json::from_str(THEMES).unwrap();
    data[&cfg.defaults.theme]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| format!("--{k}:{};", s(v)))
        .collect()
}
pub fn login(a: &App, err: &str) -> Result<Html<String>> {
    Ok(Html(
        include_str!("../templates/login.html")
            .replace("__THEME__", &palette(&a.config.read()?))
            .replace("__ERR__", &esc(err)),
    ))
}
fn option(v: impl ToString, text: impl ToString, selected: bool) -> String {
    format!(
        r#"<option value="{}"{}>{}</option>"#,
        esc(&v.to_string()),
        if selected { " selected" } else { "" },
        esc(&text.to_string())
    )
}
fn rows_html(rows: &[V]) -> String {
    if rows.is_empty() {
        return r#"<tr><td colspan="5"><div class="empty">No trackers yet. Use + Add tracker or import from qBittorrent, Prowlarr or Jackett in Settings.</div></td></tr>"#.into();
    }
    let mut out = String::new();
    for r in rows {
        let field = |k: &str| esc(s(&r[k]));
        let state = field("state");
        let name = field("name");
        let id = field("id");
        let href = if s(&r["url"]).is_empty() {
            String::new()
        } else {
            format!(r#"href="{}""#, field("url"))
        };
        let mut icons = String::new();
        if r["activity_source"] == "manual" {
            icons.push_str("<i title='Marked by hand'>✎</i>");
        }
        if !s(&r["notes"]).is_empty() {
            write!(
                icons,
                "<span class='note' title='{}'>≡</span>",
                field("notes")
            )
            .unwrap();
        }
        if !r["blind"].is_null() {
            icons.push_str(
                "<span class='blind' title='Open this row to review login detection'>?</span>",
            );
        }
        if !r["veto"].is_null() {
            write!(
                icons,
                "<span class='veto{}' title='Login detection declined on {}. {}'>⚠</span>",
                if yes(&r["veto_loop"]) { " loop" } else { "" },
                esc(s(&r["veto"]["path"])),
                if yes(&r["veto_loop"]) {
                    "Change this tracker’s link to a different page."
                } else {
                    "Try a different page."
                }
            )
            .unwrap();
        }
        if yes(&r["muted"]) {
            icons.push_str("<span class='muted' title='Muted until state changes'>◌</span>");
        }
        let hidden = if yes(&r["verified"]) || state == "immune" {
            "display:none"
        } else {
            ""
        };
        let query = esc(&[
            "id",
            "name",
            "host",
            "extra_hosts",
            "url",
            "alias",
            "notes",
            "software",
            "activity_mode",
            "announce_urls",
        ]
        .iter()
        .map(|k| r[*k].to_string())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase());
        let rank = logic::STATES.iter().position(|x| *x == state).unwrap();
        let left = r["days_left"].as_i64();
        let since = r["days_since"].as_i64();
        let days = r["effective_limit"].as_i64().unwrap();
        let age = match since {
            None => "never".into(),
            Some(0) => "today".into(),
            Some(n) => format!("{n}d ago"),
        };
        let pct = (since.unwrap_or(0) as f64 * 100. / days as f64).clamp(0., 100.);
        let label = if yes(&r["immune"]) && r["immune_reason"] != "" {
            field("immune_reason")
        } else {
            field("label")
        };
        let unit = match state.as_str() {
            "expired" => "days over",
            "immune" => "exempt",
            "session" => "re-auth",
            "unknown" => "no data",
            _ => "days left",
        };
        write!(out,r#"<tr class="row" id="t-{id}" tabindex="0" aria-expanded="false" data-nm="{name}" data-q="{query}" data-state="{state}" data-st="{rank}" data-left="{}" data-el="{pct}" data-row="{}" style="--c:var(--{state})">
 <td class="s"></td><td class="nm"><a {href} target="_blank" rel="noreferrer">{name}</a>{icons}<span class="m2"><span class="sw">{}</span><span class="q" style="{hidden}">unconfirmed</span></span></td>
 <td class="st" title="{}">{label}</td><td class="n">{}<small>{unit}</small></td>
 <td class="el"><div class="elm">{age} · {days}d</div><div class="meter{}"><i style="--p:{}%"></i></div></td></tr>"#,
 left.map(|n|n.to_string()).unwrap_or_default(),esc(&r.to_string()),field("software"),field("reason"),left.map(|v|v.abs().to_string()).unwrap_or("—".into()),if state == "immune" {" none"}else{""},pct.max(3.)).unwrap();
    }
    out
}
fn legend(rows: &[V]) -> String {
    let mut out = format!(
        r#"<div class="tot" data-f="" role="button" tabindex="0"><b>{}</b><span>trackers</span></div>"#,
        rows.len()
    );
    for state in logic::STATES {
        let n = rows.iter().filter(|r| r["state"] == state).count();
        let attrs = if n == 0 {
            "class='zero'".into()
        } else {
            format!("data-f='{state}' role='button' tabindex='0'")
        };
        write!(
            out,
            "<div {attrs} style='--c:var(--{state})'><b>{n}</b><span>{}</span></div>",
            if state == "session" {
                "logged out"
            } else {
                state
            }
        )
        .unwrap();
    }
    out
}
fn destinations(a: &App) -> Result<String> {
    let mut out = String::new();
    for d in notify::masked(a)?.as_array().unwrap() {
        let on = yes(&d["enabled"]);
        write!(out,"<div class='nd{}' data-id='{}'><span class='nd-n'>{}</span><span class='nd-u'>{}</span>",if on{""}else{" off"},esc(s(&d["id"])),esc(&fallback(s(&d["name"]).into(),s(&d["scheme"]))),esc(s(&d["url"]))).unwrap();
        if yes(&d["env"]) {
            out.push_str("<span class='nd-src'>from .env</span>");
        } else {
            write!(out,"<button class='lk' data-act='toggle'>{}</button><button class='lk' data-act='test'>Test</button><button class='lk' data-act='del'>Remove</button>",if on{"On"}else{"Off"}).unwrap();
        }
        out.push_str("</div>");
    }
    Ok(out)
}
pub async fn dashboard(State(a): State<App>) -> Result<Html<String>> {
    let cfg = a.config.read()?;
    let d = &cfg.defaults;
    let rows = logic::statuses(&a)?;
    let method = auth::method(&a.db)?;
    let user = esc(&a.db.get("auth_user")?);
    let script = userscript::link(&a, &cfg);
    let rev = a.db.get("userscript_rev")?;
    let mut banner = if method == "none" {
        r#"<div class="banner" id="ban"><b>No sign-in configured.</b> Anyone who can reach this page can change your settings.<span class="sp"><button class="lk pri js-authcfg">Set one up</button><button class="lk" id="banx">Dismiss</button></span></div>"#.to_owned()
    } else {
        String::new()
    };
    let ver = if rev.is_empty() {
        "not served yet".into()
    } else {
        format!("2.0.{rev}")
    };
    let seen = a.db.get("script_seen")?;
    let hash = userscript::digest(&a, &cfg);
    if !rev.is_empty()
        && !script.is_empty()
        && (a.db.get("userscript_hash")? != hash || !seen.is_empty() && seen != ver)
    {
        write!(banner,r#"<div class="banner warn" id="stale" data-v="{hash}"><b>Your userscript is out of date.</b> Update and visit a tracker to confirm.<span class="sp"><a class="lk pri" href="{}">Update now</a><button class="lk" id="stalex">Dismiss</button></span></div>"#,esc(&script)).unwrap();
    }
    let q = qbit::Settings::load(&a.db)?.view(&a.db)?;
    let last = &q["last_sync"];
    let count = rows
        .iter()
        .filter(|r| yes(&r["alerting"]) && !yes(&r["muted"]))
        .count();
    let last_check = a.db.get("last_check")?;
    let source = a.db.get("import_source")?;
    let mut values: HashMap<&str, String> = HashMap::from([
        (
            "TITLE",
            format!(
                "{}Idlarr-rs - Account Activity Monitor",
                if count > 0 {
                    format!("({count}) ")
                } else {
                    String::new()
                }
            ),
        ),
        ("THEMEDATA", THEMES.into()),
        ("THEME", palette(&cfg)),
        ("ROWS", rows_html(&rows)),
        ("LEGEND", legend(&rows)),
        ("BANNER", banner),
        (
            "SIGNOUT",
            if method == "forms" {
                "<button class='signout' id='hout' title='Sign out'>↪</button>"
            } else {
                ""
            }
            .into(),
        ),
        (
            "setTheme",
            ["slate", "vitals", "paper", "nocturne", "contrast"]
                .iter()
                .map(|k| {
                    option(
                        k,
                        format!("{}{}", k[..1].to_uppercase(), &k[1..]),
                        **k == d.theme,
                    )
                })
                .collect(),
        ),
        (
            "setTz",
            chrono_tz::TZ_VARIANTS
                .iter()
                .map(|z| option(z, z, *z == cfg.tz))
                .collect(),
        ),
        (
            "setHour",
            (0..24)
                .map(|h| option(h, format!("{h:02}:00"), h == d.check_hour))
                .collect(),
        ),
        (
            "setPct",
            (40..=95)
                .map(|p| {
                    option(
                        p as f64 / 100.,
                        format!("{p}%"),
                        p == (d.alert_at_pct * 100.).round() as i32,
                    )
                })
                .collect(),
        ),
        (
            "setAlive",
            (0..=90)
                .map(|n| {
                    option(
                        n,
                        match n {
                            0 => "Off".into(),
                            1 => "Daily".into(),
                            7 => "Weekly".into(),
                            30 => "Monthly".into(),
                            _ => format!("Every {n} days"),
                        },
                        n == d.alive_push_days,
                    )
                })
                .collect(),
        ),
        (
            "setDisc",
            option(0, "Off", !d.discreet_all) + &option(1, "All trackers", d.discreet_all),
        ),
        ("STATUS", esc(&d.status_url)),
        ("KEEP", d.backup_keep.to_string()),
        (
            "AUTH_STATUS",
            if method == "none" {
                "Not configured".into()
            } else {
                format!("{user} · {method}")
            },
        ),
        ("AUTH_USER", user),
        (
            "amm",
            option("forms", "Forms", method != "basic")
                + &option("basic", "Basic", method == "basic")
                + &option("none", "None", false),
        ),
        (
            "CURRENT",
            if method == "none" { "disabled" } else { "" }.into(),
        ),
        (
            "LOGOUT",
            if method == "forms" { "" } else { "hidden" }.into(),
        ),
        ("QB_URL", esc(s(&q["url"]))),
        ("QB_USER", esc(s(&q["username"]))),
        (
            "QB_HINT",
            if yes(&q["has_password"]) { "Saved" } else { "" }.into(),
        ),
        (
            "QB_ON",
            if yes(&q["enabled"]) { "checked" } else { "" }.into(),
        ),
        ("QB_MIN", q["sync_minutes"].to_string()),
        (
            "QB_ZERO",
            if yes(&q["ignore_zero_downloaded"]) {
                "checked"
            } else {
                ""
            }
            .into(),
        ),
        (
            "QB_LAST",
            if last.is_null() {
                "Not synced yet".into()
            } else {
                format!(
                    "{} · {}",
                    esc(s(&last["at"])),
                    if yes(&last["ok"]) {
                        "Success"
                    } else {
                        "Failed"
                    }
                )
            },
        ),
        ("QB_JS", include_str!("../templates/qbit.js").into()),
        (
            "HOSTS",
            cfg.trackers
                .iter()
                .filter(|t| !t.host.is_empty() || !t.extra_hosts.is_empty())
                .count()
                .to_string(),
        ),
        (
            "ENDPOINT",
            config::http(&d.status_url)
                .map(|u| esc(&config::host(&u)))
                .unwrap_or("Set the status page URL in General".into()),
        ),
        ("LINK", esc(&script)),
        (
            "ims",
            option("prowlarr", "Prowlarr", source != "jackett")
                + &option("jackett", "Jackett", source == "jackett"),
        ),
        ("IMPORT_URL", esc(&a.db.get("import_url")?)),
        (
            "KEYHINT",
            if a.db.get("import_key")?.is_empty() {
                "API key"
            } else {
                "Saved · leave blank to reuse"
            }
            .into(),
        ),
        (
            "REMEMBER",
            if a.db.get("import_remember")? == "0" {
                ""
            } else {
                "checked"
            }
            .into(),
        ),
        ("DEST_COUNT", notify::urls(&a)?.len().to_string()),
        ("DESTS", destinations(&a)?),
        ("KEY", esc(&a.db.get("api_key")?)),
        ("VERSION", esc(&a.version)),
        ("COUNT", rows.len().to_string()),
        ("SCRIPT", esc(&ver)),
        ("LAST", esc(&fallback(last_check.clone(), "not yet"))),
        (
            "DB_SIZE",
            format!(
                "{} KB",
                a.db.0.lock().unwrap().query_row(
                    "SELECT page_count * page_size / 1024 FROM pragma_page_count, pragma_page_size",
                    [],
                    |r| r.get::<_, i64>(0)
                )?
            ),
        ),
    ]);
    for (k, job) in [
        ("ACT_CHECK", "check"),
        ("ACT_BACKUP", "backup"),
        ("ACT_ALERT", "alert"),
        ("ACT_HEARTBEAT", "heartbeat"),
    ] {
        let log = a.db.json(&format!("act_{job}"))?;
        let mut html = format!(
            "<span class='val {}'>{}</span><em class='act-d'>{}</em>",
            if yes(&log["ok"]) { "on" } else { "off" },
            esc(log["at"].as_str().unwrap_or("never")),
            esc(s(&log["detail"]))
        );
        if job == "check" {
            let now = Utc::now().with_timezone(&cfg.tz);
            let when = if last_check == now.date_naive().to_string() {
                "tomorrow"
            } else if now.hour() >= d.check_hour {
                "due now"
            } else {
                "today"
            };
            write!(
                html,
                "<em class='act-d'>{when} · {:02}:00</em>",
                d.check_hour
            )
            .unwrap();
        }
        values.insert(k, html);
    }
    let sheet = include_str!("../templates/settings.html")
        .replace("__QBIT__", include_str!("../templates/qbit.html"));
    let sheet = if script.is_empty() {
        sheet.replace("<a class=\"lk pri\" href=\"__LINK__\">Install</a><button class=\"lk\" id=\"cpjs\" data-u=\"__LINK__\">Copy URL</button>","Set a status URL first")
    } else {
        sheet
    };
    let page = include_str!("../templates/index.html").replace("__SHEET__", &sheet);
    static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| Regex::new("__([A-Za-z_]+)__").unwrap());
    Ok(Html(
        PLACEHOLDER
            .replace_all(&page, |m: &regex::Captures| values[&m[1]].clone())
            .into_owned(),
    ))
}
