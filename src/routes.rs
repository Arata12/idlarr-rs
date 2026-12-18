use super::*;
use axum::{
    Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::header,
    middleware,
    routing::{delete, get, post},
};
type Api = Result<Json<V>>;
type A = State<App>;
type Id = Path<String>;
pub fn router(a: App) -> Router {
    Router::new()
        .route("/", get(ui::dashboard))
        .route(
            "/login",
            get(|State(a): A| async move { ui::login(&a, "") }).post(auth::login),
        )
        .route("/logout", post(auth::logout))
        .route("/healthz", get(health))
        .route("/ping", post(ping))
        .route("/idlarr.user.js", get(script))
        .route(
            "/api/auth",
            get(|State(a): A| async move { auth::info(&a.db).map(Json) }).post(auth::configure),
        )
        .route("/api/apikey", post(regenerate))
        .route("/api/token", post(rotate_token))
        .route("/api/status", get(status))
        .route("/api/summary", get(summary))
        .route("/api/history/{id}", get(history))
        .route("/api/tracker", post(add))
        .route("/api/tracker/{id}", delete(remove))
        .route("/api/limit/{id}", post(limit))
        .route("/api/mark/{id}", post(mark))
        .route("/api/unmark/{id}", post(unmark))
        .route("/api/mute/{id}", post(mute))
        .route("/api/blind/{id}", post(blind_one))
        .route("/api/settings", post(settings))
        .route("/api/config", get(download).post(restore))
        .route("/api/import", post(import))
        .route("/api/check", post(check))
        .route("/api/notify", get(notify_list).post(notify_add))
        .route("/api/notify/{id}", post(notify_edit).delete(notify_remove))
        .route("/api/notify/{id}/test", post(notify_one_test))
        .route("/api/test-notify", post(test_notify))
        .route("/api/qbit", get(qget).post(qsave))
        .route("/api/qbit/test", post(qtest))
        .route("/api/qbit/announces", get(qbit_announces))
        .route("/api/qbit/sync", post(qbit_sync))
        .route("/api/qbit/import", post(qbit_import))
        .layer(middleware::from_fn_with_state(a.clone(), auth::gate))
        .with_state(a)
}
async fn ping(State(a): A, Json(v): Json<V>) -> Api {
    logic::ping(&a, &v).map(Json)
}
async fn status(State(a): A, key: Option<axum::Extension<auth::ReadOnly>>) -> Result<Json<Vec<V>>> {
    let mut rows = logic::statuses(&a)?;
    if key.is_some() {
        rows.iter_mut().for_each(logic::redact);
    }
    Ok(Json(rows))
}
async fn summary(State(a): A) -> Api {
    logic::summary(&a).map(Json)
}
async fn blind_one(State(a): A, Path(id): Id, Json(v): Json<V>) -> Api {
    logic::answer(&a, &id, &v).map(Json)
}
async fn import(State(a): A, Json(v): Json<V>) -> Api {
    import::import(&a, &v).await.map(Json)
}
async fn check(State(a): A) -> Api {
    scheduler::run_daily_check(&a, true).await.map(Json)
}
async fn notify_one_test(State(a): A, Path(id): Id) -> Api {
    notify::test(&a, Some(&id)).await.map(Json)
}
async fn test_notify(State(a): A) -> Api {
    notify::test(&a, None).await.map(Json)
}
async fn qbit_announces(State(a): A) -> Api {
    qbit::announces(&a).await.map(Json)
}
async fn qbit_sync(State(a): A) -> Api {
    qbit::sync(&a).await.map(Json)
}
async fn qbit_import(State(a): A, Json(v): Json<V>) -> Api {
    qbit::import(&a, &v).map(Json)
}
async fn restore(State(a): A, Json(v): Json<V>) -> Api {
    a.config.restore(s(&v["yaml"])).map(Json)
}
async fn notify_list(State(a): A) -> Api {
    notify::masked(&a).map(Json)
}
async fn notify_add(State(a): A, Json(v): Json<V>) -> Api {
    notify::edit(&a, None, &v, false).map(Json)
}
async fn notify_edit(State(a): A, Path(id): Id, Json(v): Json<V>) -> Api {
    notify::edit(&a, Some(&id), &v, false).map(Json)
}
async fn notify_remove(State(a): A, Path(id): Id) -> Api {
    notify::edit(&a, Some(&id), &V::Null, true).map(Json)
}
async fn health(State(a): A) -> Api {
    Ok(Json(
        json!({"ok":true,"version":a.version,"trackers":a.config.read()?.trackers.len()}),
    ))
}
async fn script(State(a): A) -> Result<Response> {
    Ok((
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        userscript::render(&a)?,
    )
        .into_response())
}
async fn download(State(a): A) -> Result<Response> {
    let filename = format!(
        "attachment; filename=\"trackers-{}.yml\"",
        Utc::now().with_timezone(&a.config.read()?.tz).date_naive()
    );
    Ok((
        [
            (header::CONTENT_TYPE, "text/yaml; charset=utf-8"),
            (header::CONTENT_DISPOSITION, &filename),
        ],
        a.config.download()?,
    )
        .into_response())
}
async fn regenerate(State(a): A) -> Api {
    let key = secret();
    a.db.set("api_key", &key)?;
    Ok(Json(json!({"api_key":key})))
}
async fn rotate_token(State(a): A) -> Api {
    if a.token_locked {
        return Err(conflict(
            "Token is set via IDLARR_TOKEN environment variable",
        ));
    }
    let cfg = a.config.read()?;
    let mut token = a.token.write().unwrap();
    let next = secret();
    a.db.set("idlarr_token", &next)?;
    *token = next;
    Ok(Json(
        json!({"token_rotated":true,"script_url":userscript::script_url(&cfg,&token)}),
    ))
}
async fn history(
    State(a): A,
    Path(id): Id,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Api {
    let cfg = a.config.read()?;
    cfg.find(&id)?;
    let limit = params
        .get("limit")
        .and_then(|v| v.parse().ok())
        .unwrap_or(5);
    Ok(Json(json!(a.db.history(
        &id,
        limit,
        cfg.tz,
        db::History::List
    )?)))
}
fn fields(v: &V, allowed: &V) -> Result<V> {
    let mut out = json!({});
    for (k, value) in v.as_object().ok_or_else(|| bad("Expected an object"))? {
        if allowed.get(k).is_none() || value.is_null() {
            continue;
        }
        let value = match value {
            V::String(text) if allowed[k].is_number() => {
                serde_json::from_str(text.trim()).map_err(|_| bad(format!("Invalid {k}")))?
            }
            V::String(text) => json!(text.trim()),
            _ => value.clone(),
        };
        out[k] = value;
    }
    if out == json!({}) {
        return Err(bad("Nothing to update"));
    }
    if let Ok(day) = s(&out["snooze_until"]).parse::<NaiveDate>()
        && (day - Utc::now().date_naive()).num_days() > 365
    {
        return Err(bad("Snooze cannot exceed one year"));
    }
    Ok(out)
}
async fn add(State(a): A, Json(v): Json<V>) -> Api {
    let entry = fields(&v, &json!(Tracker::default()))?;
    let id = a.config.edit(|doc| config::add(doc, entry))?;
    logic::row(&a, &id).map(Json)
}
async fn remove(State(a): A, Path(id): Id) -> Api {
    let n = a.config.edit(|doc| {
        config::entry(doc, &id)?;
        let list = doc["trackers"].as_array_mut().unwrap();
        list.retain(|t| t["id"] != id);
        Ok(list.len())
    })?;
    for key in ["mute", "blind", "veto", "alerted", "qbit_stats"] {
        a.db.del(&format!("{key}_{id}"))?;
    }
    Ok(Json(json!({"ok":true,"removed":id,"trackers":n})))
}
async fn limit(State(a): A, Path(id): Id, Json(v): Json<V>) -> Api {
    let mut allowed = json!(Tracker::default());
    allowed.as_object_mut().unwrap().remove("id");
    let update = fields(&v, &allowed)?;
    a.config.edit(|doc| {
        config::entry(doc, &id)?
            .as_object_mut()
            .unwrap()
            .extend(update.as_object().unwrap().clone());
        Ok(())
    })?;
    if update.get("auth_sel").is_some() {
        a.db.del(&format!("blind_{id}"))?;
    }
    if update.get("announce_urls").is_some() {
        a.db.del(&format!("qbit_stats_{id}"))?;
    }
    logic::row(&a, &id).map(Json)
}
async fn settings(State(a): A, Json(v): Json<V>) -> Api {
    let update = fields(&v, &json!(config::Defaults::default()))?;
    a.config.edit(|doc| {
        doc["defaults"]
            .as_object_mut()
            .unwrap()
            .extend(update.as_object().unwrap().clone());
        Ok(())
    })?;
    Ok(Json(json!(a.config.read()?.defaults)))
}
fn optional(body: &Bytes) -> Result<V> {
    if body.is_empty() {
        Ok(json!({}))
    } else {
        serde_json::from_slice(body).map_err(|_| bad("Invalid JSON"))
    }
}
async fn mark(State(a): A, Path(id): Id, body: Bytes) -> Api {
    let v = optional(&body)?;
    let cfg = a.config.read()?;
    let kind = s(&v["kind"]);
    let default = if cfg.find(&id)?.activity_mode == "download" {
        "download"
    } else {
        "auth"
    };
    let kind = if kind.is_empty() { default } else { kind };
    if !matches!(kind, "download" | "auth") {
        return Err(bad("Choose auth or download"));
    }
    a.db.record(&id, kind, Utc::now(), "manual", None)?;
    a.db.del(&format!("mute_{id}"))?;
    logic::row(&a, &id).map(Json)
}
async fn unmark(State(a): A, Path(id): Id, body: Bytes) -> Api {
    let cfg = a.config.read()?;
    cfg.find(&id)?;
    let mode = if yes(&optional(&body)?["all"]) {
        db::History::UndoAny
    } else {
        db::History::UndoManual
    };
    let removed = a.db.history(&id, 1, cfg.tz, mode)?.pop();
    Ok(Json(json!({"removed":removed,"row":logic::row(&a,&id)?})))
}
async fn mute(State(a): A, Path(id): Id, body: Bytes) -> Api {
    let row = logic::row(&a, &id)?;
    let key = format!("mute_{id}");
    if optional(&body)?["mute"] == false {
        a.db.del(&key)?;
    } else {
        if !yes(&row["alerting"]) {
            return Err(bad("This tracker is not alerting"));
        }
        a.db.set(
            &key,
            &json!({"state":row["state"],"at":iso(Utc::now())}).to_string(),
        )?;
    }
    logic::row(&a, &id).map(Json)
}
async fn qget(State(a): A) -> Api {
    qbit::Settings::load(&a.db)?.view(&a.db).map(Json)
}
async fn qsave(State(a): A, Json(v): Json<V>) -> Api {
    let mut set = qbit::Settings::load(&a.db)?;
    set.apply(&v)?;
    set.save(&a.db)?;
    set.view(&a.db).map(Json)
}
async fn qtest(State(a): A, body: Bytes) -> Api {
    qbit::test(&a, &optional(&body)?).await.map(Json)
}
