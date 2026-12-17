use super::*;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{HeaderMap, Request},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::TimeDelta;
use std::os::unix::fs::PermissionsExt;
use tempfile::TempDir;
use tower::ServiceExt;

struct Fixture {
    a: App,
    dir: TempDir,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        let a = Core::open(p.join("db"), p.join("trackers.yml"), p.join("backup")).unwrap();
        Self { a, dir }
    }
    async fn call(
        &self,
        method: &str,
        path: &str,
        v: V,
        headers: &[(&str, &str)],
        status: u16,
    ) -> (HeaderMap, V) {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json");
        for (k, value) in headers {
            req = req.header(*k, *value);
        }
        let result = routes::router(self.a.clone())
            .oneshot(
                req.body(if v.is_null() {
                    Body::empty()
                } else {
                    Body::from(v.to_string())
                })
                .unwrap(),
            )
            .await
            .unwrap();
        let (parts, body) = result.into_parts();
        let text = String::from_utf8(to_bytes(body, 2_000_000).await.unwrap().to_vec()).unwrap();
        assert_eq!(
            parts.status.as_u16(),
            status,
            "{path}: {}",
            text.chars().take(200).collect::<String>()
        );
        (
            parts.headers,
            serde_json::from_str(&text).unwrap_or(V::String(text)),
        )
    }
    async fn get(&self, path: &str) -> V {
        self.call("GET", path, V::Null, &[], 200).await.1
    }
    async fn post(&self, path: &str, v: V) -> V {
        self.call("POST", path, v, &[], 200).await.1
    }
    async fn ping(&self, v: V) -> V {
        self.call(
            "POST",
            "/ping",
            v,
            &[("authorization", &format!("Bearer {}", self.a.token))],
            200,
        )
        .await
        .1
    }
}
async fn mock(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}
#[test]
fn clean_boot_hot_reload_and_normalization() {
    let f = Fixture::new();
    let store = &f.a.config;
    assert!(store.read().unwrap().trackers.is_empty());
    assert!(store.download().unwrap().contains("trackers: []"));
    let example: V = serde_yaml::from_str(include_str!("../trackers.example.yml")).unwrap();
    assert_eq!(example["trackers"], json!([]));
    let path = f.dir.path().join("trackers.yml");
    std::thread::sleep(Duration::from_millis(10));
    fs::write(&path,"defaults: {inactivity_days: 45}\ntrackers:\n  - id: x\n    url: https://www.localhost/\n    announce_urls: ['https://user:password@WWW.LOCALHOST:443/secret/announce?token=abc']").unwrap();
    let cfg = store.read().unwrap();
    let t = cfg.find("x").unwrap();
    assert_eq!(t.host, "localhost");
    assert_eq!(t.inactivity_days, 45);
    assert_eq!(t.activity_mode, "login");
    assert_eq!(t.announce_urls, ["localhost"]);
    let body = fs::read_to_string(path).unwrap();
    for forbidden in ["secret", "token", "password"] {
        assert!(!body.contains(forbidden));
    }
    assert!(store.restore("trackers: [{id: x}, {id: x}]").is_err());
    assert_eq!(body, store.download().unwrap());
}
#[test]
fn hosts_only() {
    for raw in [
        "www.LOCALHOST",
        "LOCALHOST:8080",
        "udp://WWW.LOCALHOST:80/0123456789/announce?key=x",
        "https://user:pwd@localhost:443/key#token",
    ] {
        assert_eq!(qbit::announce_host(raw).as_deref(), Some("localhost"));
    }
    for raw in ["** [DHT] **", "** [PeX] **", "file:///unsafe", ""] {
        assert!(qbit::announce_host(raw).is_none());
    }
}
#[test]
fn countdown_modes_and_priority() {
    let f = Fixture::new();
    let db = &f.a.db;
    let cfg = f.a.config.read().unwrap();
    let now = Utc::now();
    let mut t = Tracker {
        id: "t".into(),
        activity_mode: "login".into(),
        inactivity_days: 60,
        alert_at_pct: 0.65,
        ..Tracker::default()
    };
    let eval = |t: &Tracker| logic::evaluate(db, &cfg, t, now).unwrap();
    assert_eq!(eval(&t)["state"], "unknown");
    for (age, state) in [
        (62, "expired"),
        (60, "expired"),
        (55, "critical"),
        (46, "warn"),
        (39, "due"),
        (38, "ok"),
    ] {
        db.record("t", "auth", now - TimeDelta::days(age), "manual", None)
            .unwrap();
        assert_eq!(eval(&t)["state"], state);
    }
    db.record("t", "visit", now, "userscript", None).unwrap();
    assert_eq!(eval(&t)["label"], "logged out");
    t.activity_mode = "download".into();
    assert!(s(&eval(&t)["reason"]).contains("No download"));
    db.record(
        "t",
        "download",
        now - TimeDelta::days(59),
        "qbittorrent",
        None,
    )
    .unwrap();
    assert_eq!(eval(&t)["state"], "critical");
    assert!(s(&eval(&t)["reason"]).contains("Download"));
    t.activity_mode = "either".into();
    assert_eq!(eval(&t)["state"], "session");
    assert_eq!(eval(&t)["activity_source"], "manual");
    db.record(
        "t",
        "download",
        now - TimeDelta::days(2),
        "qbittorrent",
        None,
    )
    .unwrap();
    assert_eq!(eval(&t)["state"], "ok");
    assert_eq!(eval(&t)["activity_source"], "qbittorrent");
    t.snooze_until = now.date_naive().to_string();
    assert_eq!(eval(&t)["state"], "snoozed");
    assert_eq!(eval(&t)["days_left"], 58);
    t.immune = true;
    assert_eq!(eval(&t)["state"], "immune");
    assert!(eval(&t)["days_left"].is_null());

    // `both` mode: requires BOTH login and download; the older/missing one governs.
    let b = Tracker {
        id: "b".into(),
        activity_mode: "both".into(),
        inactivity_days: 60,
        alert_at_pct: 0.65,
        ..Tracker::default()
    };
    assert_eq!(eval(&b)["state"], "unknown");
    assert!(s(&eval(&b)["reason"]).contains("Log in and download"));
    db.record("b", "auth", now - TimeDelta::days(1), "userscript", None)
        .unwrap();
    assert_eq!(eval(&b)["state"], "unknown");
    assert!(s(&eval(&b)["reason"]).contains("No download"));
    db.record(
        "b",
        "download",
        now - TimeDelta::days(57),
        "qbittorrent",
        None,
    )
    .unwrap();
    assert_eq!(eval(&b)["state"], "critical");
    assert_eq!(eval(&b)["days_left"], 3);
    assert!(s(&eval(&b)["reason"]).contains("Download something"));
    assert_eq!(eval(&b)["activity_source"], "qbittorrent");
    db.record(
        "b",
        "download",
        now - TimeDelta::days(1),
        "qbittorrent",
        None,
    )
    .unwrap();
    assert_eq!(eval(&b)["state"], "ok");
    assert_eq!(eval(&b)["days_left"], 59);
    // When login is older than download, login drives the countdown.
    let b2 = Tracker {
        id: "b2".into(),
        activity_mode: "both".into(),
        inactivity_days: 30,
        alert_at_pct: 0.65,
        ..Tracker::default()
    };
    db.record("b2", "auth", now - TimeDelta::days(26), "userscript", None)
        .unwrap();
    db.record(
        "b2",
        "download",
        now - TimeDelta::days(1),
        "qbittorrent",
        None,
    )
    .unwrap();
    assert_eq!(eval(&b2)["state"], "critical");
    assert_eq!(eval(&b2)["days_left"], 4);
    assert!(s(&eval(&b2)["reason"]).contains("Log in today"));
    assert_eq!(eval(&b2)["activity_source"], "userscript");
}
#[tokio::test]
async fn tracker_lifecycle() {
    let f = Fixture::new();
    assert_eq!(f.get("/healthz").await["trackers"], 0);
    assert!(s(&f.get("/").await).contains("No trackers yet"));
    f.post("/api/settings",json!({"status_url":"http://localhost:8080","theme":"paper","check_hour":"12","backup_keep":2})).await;
    let r=f.post("/api/tracker",json!({"name":"A & B","url":"http://localhost/","software":"New","activity_mode":"download"})).await;
    assert_eq!(r["id"], "ab");
    f.call(
        "POST",
        "/api/limit/ab",
        json!({"inactivity_days":0}),
        &[],
        400,
    )
    .await;
    let row=f.post("/api/limit/ab",json!({"discreet":true,"alias":"Personal","inactivity_days":"30","announce_urls":["http://localhost/token/announce"],"verified":true,"notes":"</script>"})).await;
    assert_eq!(row["announce_urls"], json!(["localhost"]));
    let html = f.get("/").await;
    for text in [
        "A &amp; B",
        "qBittorrent",
        "id=\"s-qbit\"",
        "&lt;/script&gt;",
        "id=\"t-ab\"",
    ] {
        assert!(s(&html).contains(text), "{text}");
    }
    let script = f.get("/idlarr.user.js").await;
    assert!(s(&script).contains("*://*.localhost/*"));
    assert!(!s(&script).contains("{{"));
    assert_eq!(script, f.get("/idlarr.user.js").await);
    let row = f.post("/api/mark/ab", V::Null).await;
    assert_eq!(row["download_source"], "manual");
    f.post("/api/mark/ab", json!({"kind":"auth"})).await;
    assert_eq!(f.get("/api/history/ab").await[0]["kind"], "auth");
    assert_eq!(
        f.post("/api/unmark/ab", V::Null).await["removed"]["kind"],
        "auth"
    );
    let summary = f.get("/api/summary").await;
    assert_eq!(summary["worst"]["name"], "Personal");
    assert!(s(&summary["worst"]["id"]).starts_with("private-"));
    assert_eq!(summary["counts"]["ok"], 1);
    let yaml = f.get("/api/config").await;
    f.call("DELETE", "/api/tracker/ab", V::Null, &[], 200).await;
    assert_eq!(f.get("/api/status").await, json!([]));
    let restore = f.post("/api/config", json!({"yaml":yaml})).await;
    assert!(f.dir.path().join(s(&restore["backup"])).exists());
    assert_eq!(f.get("/api/history/ab").await[0]["kind"], "download");
}
#[tokio::test]
async fn diagnostics_dedupe_and_mute() {
    let f = Fixture::new();
    f.post(
        "/api/tracker",
        json!({"name":"T","url":"https://localhost/profile"}),
    )
    .await;
    f.a.db
        .record("t", "auth", Utc::now() - TimeDelta::days(7), "manual", None)
        .unwrap();
    f.call("POST", "/ping", json!({"tracker":"t"}), &[], 401)
        .await;
    f.ping(json!({"tracker":"t","kind":"visit"})).await;
    f.ping(json!({"tracker":"t","kind":"blind","cand":["body",".profile"]}))
        .await;
    f.ping(json!({"tracker":"t","kind":"veto","path":"/profile"}))
        .await;
    let rows = f.get("/api/status").await;
    assert_eq!(rows[0]["label"], "can't tell");
    assert_eq!(rows[0]["veto_loop"], true);
    assert_eq!(f.post("/api/mute/t", json!({})).await["muted"], true);
    let r = f.post("/api/blind/t", json!({"answer":"yes"})).await;
    assert_eq!(r["auth_sel"], ".profile");
    assert_eq!(r["muted"], false);
    let r = f.ping(json!({"tracker":"t"})).await;
    assert_eq!(r["deduped"], true);
    assert_eq!(r["authSel"], ".profile");
    f.post("/api/limit/t", json!({"url":"https://localhost/browse"}))
        .await;
    f.ping(json!({"tracker":"t"})).await;
    assert!(f.get("/api/status").await[0]["veto"].is_null());
}
#[tokio::test]
async fn credentials_sessions_and_keys() {
    let f = Fixture::new();
    f.post("/api/settings", json!({"status_url":"http://localhost"}))
        .await;
    let key = f.post("/api/apikey", json!({})).await;
    let (headers, _) = f
        .call(
            "POST",
            "/api/auth",
            json!({"method":"forms","username":"me","password":"password1"}),
            &[],
            200,
        )
        .await;
    let cookie = headers["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    f.call("GET", "/", V::Null, &[], 303).await;
    f.call("GET", "/api/status", V::Null, &[], 401).await;
    f.call(
        "GET",
        "/api/status",
        V::Null,
        &[("x-api-key", s(&key["api_key"]))],
        200,
    )
    .await;
    f.call(
        "POST",
        "/api/apikey",
        V::Null,
        &[("x-api-key", s(&key["api_key"]))],
        401,
    )
    .await;
    f.call(
        "GET",
        "/api/qbit",
        V::Null,
        &[("x-api-key", s(&key["api_key"]))],
        401,
    )
    .await;
    f.call("GET", "/idlarr.user.js", V::Null, &[], 401).await;
    f.get(&format!("/idlarr.user.js?token={}", f.a.token)).await;
    f.post("/login", json!({"username":"me","password":"password1"}))
        .await;
    f.call("POST","/api/auth",json!({"method":"basic","username":"me","current_password":"password1","password":"password2"}),&[("cookie",cookie)],200).await;
    let (headers, _) = f
        .call("GET", "/", V::Null, &[("cookie", cookie)], 401)
        .await;
    assert!(headers.contains_key("www-authenticate"));
    let basic = format!("Basic {}", STANDARD.encode("me:password2"));
    f.call(
        "GET",
        "/api/auth",
        V::Null,
        &[("authorization", &basic)],
        200,
    )
    .await;
    f.get("/healthz").await;
    auth::reset(&f.a.db).unwrap();
    assert_eq!(f.get("/api/auth").await["method"], "none");
}
#[tokio::test]
async fn qbit_login_discovery_sync_link_and_password() {
    let f = Fixture::new();
    let api=Router::new()
 .route("/api/v2/auth/login",post(|body:String|async move{
 assert!(body.contains("username=local")&&body.contains("password=private"));
 ([("set-cookie","SID=local; Path=/; HttpOnly")],"Ok.")
 }))
 .route("/api/v2/app/version",get(||async{"v5"}))
 .route("/api/v2/torrents/info",get(|headers:HeaderMap|async move{
 assert_eq!(headers["cookie"],"SID=local");
 Json(json!([
 {"name":"first","tracker":"https://www.LOCALHOST:443/passkey/announce?token=secret","completion_on":1700000000,"added_on":1600000000,"downloaded":0},
 {"name":"in progress","tracker":"","hash":"abc","added_on":1710000000,"downloaded":1,"completion_on":-1},
 {"name":"inactive","tracker":"udp://localhost:80/foo","added_on":1720000000,"downloaded":0}
 ]))
 }))
 .route("/api/v2/torrents/trackers",get(|uri:axum::http::Uri|async move{
 assert_eq!(uri.query(),Some("hash=abc"));
 Json(json!([{"url":"** [DHT] **"},{"url":"http://localhost/anotherkey/announce"},{"url":"udp://localhost:80/announce"},{"url":"http://127.0.0.1/announce"}]))
 }));
    let url = mock(api).await;
    let cfg = f
        .post(
            "/api/qbit",
            json!({"url":url,"username":"local","password":"private","enabled":true}),
        )
        .await;
    assert_eq!(cfg["sync_minutes"], 15);
    assert_eq!(cfg["has_password"], true);
    assert!(!cfg.to_string().contains("private"));
    f.post("/api/qbit", json!({"password":"","sync_minutes":8}))
        .await;
    let test = f.post("/api/qbit/test", V::Null).await;
    assert_eq!(
        test,
        json!({"ok":true,"version":"v5","torrent_count":3,"announce_count":2})
    );
    let hosts = f.get("/api/qbit/announces").await;
    assert!(!hosts.to_string().contains("passkey"));
    assert!(!hosts.to_string().contains("secret"));
    let h = &hosts[1];
    assert_eq!(h["announce_host"], "localhost");
    assert_eq!(h["torrent_count"], 3);
    assert_eq!(h["last_torrent_name"], "in progress");
    assert_eq!(
        h["last_completed"],
        json!(DateTime::from_timestamp(1700000000, 0))
    );
    assert_eq!(
        h["last_added"],
        json!(DateTime::from_timestamp(1720000000, 0))
    );
    f.post("/api/qbit/import",json!({"entries":[{"name":"New","announce_host":"localhost","url":"http://localhost/","activity_mode":"download","inactivity_days":90}]})).await;
    f.post(
        "/api/qbit/import",
        json!({"link_tracker_id":"new","announce_urls":["http://127.0.0.1/passkey/announce"]}),
    )
    .await;
    assert_eq!(
        f.get("/api/qbit/announces").await[0]["matched_tracker_id"],
        "new"
    );
    assert!(!s(&f.get("/api/config").await).contains("passkey"));
    assert_eq!(
        f.post("/api/qbit/sync", V::Null).await["updated"],
        json!(["new"])
    );
    assert_eq!(f.post("/api/qbit/sync", V::Null).await["updated_count"], 0);
    let status = f.get("/api/status").await;
    assert_eq!(status[0]["qbit_torrent_count"], 3);
    assert_eq!(
        status[0]["last_download"],
        json!(DateTime::from_timestamp(1710000000, 0))
    );
    assert_eq!(status[0]["download_source"], "qbittorrent");
    assert_eq!(status[0]["qbit_last_torrent"], "in progress");
    assert_eq!(f.get("/api/history/new").await.as_array().unwrap().len(), 1);
    f.post("/api/unmark/new", V::Null).await;
    f.post("/api/check", V::Null).await;
    assert_eq!(f.get("/api/history/new").await[0]["kind"], "download");
    assert_eq!(
        f.post("/api/qbit", json!({"clear_password":true})).await["has_password"],
        false
    );
}
#[tokio::test]
async fn qbit_without_credentials_and_no_activity() {
    let f = Fixture::new();
    let url=mock(Router::new().route("/api/v2/torrents/info",get(||async{Json(json!([{"tracker":"http://localhost/announce","downloaded":0,"added_on":1710000000}]))}))).await;
    f.post("/api/qbit", json!({"url":url})).await;
    assert!(f.get("/api/qbit/announces").await[0]["last_download"].is_null());
}
#[tokio::test]
async fn indexer_preview_apply_forget() {
    let f = Fixture::new();
    let url=mock(Router::new().route("/api/v1/indexer",get(|h:HeaderMap|async move{
 assert_eq!(h["x-api-key"],"saved");Json(json!([{"name":"One","privacy":"private","indexerUrls":["http://api.localhost/"]},{"name":"Two","privacy":"public"},{"name":"Three","protocol":"usenet","fields":[{"name":"baseUrl","value":"http://127.0.0.1"}]}]))
 })).route("/api/v2.0/indexers",get(||async{Json(json!([{"name":"Other","type":"semi_private","configured":true,"site_link":"http://localhost/"}]))}))).await;
    let p = f
        .post(
            "/api/import",
            json!({"source":"prowlarr","url":url,"api_key":"saved"}),
        )
        .await;
    assert_eq!(p["found"], 2);
    assert_eq!(p["candidates"][0]["host"], "localhost");
    assert_eq!(f.get("/api/status").await, json!([]));
    let r = f
        .post(
            "/api/import",
            json!({"source":"prowlarr","url":url,"apply":true}),
        )
        .await;
    assert_eq!(r["added"], json!(["one", "three"]));
    assert_eq!(
        f.post("/api/import", json!({"set_remember":false})).await["removed"],
        true
    );
    assert_eq!(
        f.post(
            "/api/import",
            json!({"source":"jackett","url":url,"api_key":"other","remember":false})
        )
        .await["candidates"][0]["skip"],
        "already configured"
    );
}
#[tokio::test]
async fn webhook_check_heartbeat_and_repeats() {
    let f = Fixture::new();
    let messages = Arc::new(Mutex::new(vec![]));
    let capture = messages.clone();
    let url = mock(Router::new().route(
        "/private",
        post(move |Json(v): Json<V>| async move {
            capture.lock().unwrap().push(v);
            StatusCode::OK
        }),
    ))
    .await;
    let id = f
        .post("/api/notify", json!({"url":format!("{url}/private")}))
        .await["id"]
        .clone();
    assert!(!f.get("/api/notify").await.to_string().contains("private"));
    f.post(&format!("/api/notify/{}/test", s(&id)), V::Null)
        .await;
    f.post("/api/test-notify", V::Null).await;
    f.post(
        "/api/settings",
        json!({"alive_push_days":7,"discreet_all":true}),
    )
    .await;
    f.post(
        "/api/tracker",
        json!({"name":"Hidden","inactivity_days":15}),
    )
    .await;
    f.a.db
        .record(
            "hidden",
            "auth",
            Utc::now() - TimeDelta::days(4),
            "userscript",
            None,
        )
        .unwrap();
    for _ in 0..2 {
        f.post("/api/check", V::Null).await;
    }
    {
        let data = messages.lock().unwrap();
        assert_eq!(data.len(), 4);
        assert_eq!(data[2]["priority"], "high");
        assert!(s(&data[2]["body"]).contains("Private tracker"));
        assert!(s(&data[3]["body"]).contains("critical"));
        assert!(!json!(*data).to_string().contains("Hidden"));
    }
    let path = format!("/api/notify/{}", s(&id));
    f.post(&path, json!({"enabled":false,"url":""})).await;
    assert!(notify::urls(&f.a).unwrap().is_empty());
    f.call("DELETE", &path, V::Null, &[], 200).await;
}
#[test]
fn snapshots_private_and_pruned() {
    let f = Fixture::new();
    let dir = &f.a.backups;
    let day = Utc::now().date_naive();
    for age in [3, 1, 0] {
        f.a.db.backup(dir, day - TimeDelta::days(age), 2).unwrap();
    }
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
    for file in [
        dir.join(format!("idlarr-{day}.db")),
        f.dir.path().join("db"),
    ] {
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            Db::open(&file).unwrap().get("idlarr_token").unwrap(),
            f.a.token
        );
    }
}
#[tokio::test]
async fn config_comments_and_rollback() {
    let f = Fixture::new();
    let original = "# shared\ndefaults:\n  check_hour: 8\ntrackers:\n  - id: a\n    inactivity_days: 55 # read rules\n    notes: hello\n";
    f.a.config.restore(original).unwrap();
    f.post("/api/limit/a", json!({"inactivity_days":50})).await;
    assert_eq!(f.a.config.download().unwrap(), original.replace("55", "50"));
    f.post("/api/tracker", json!({"name":"B"})).await;
    f.post("/api/settings", json!({"check_hour":10})).await;
    f.call("DELETE", "/api/tracker/b", V::Null, &[], 200).await;
    let previous = f.a.config.download().unwrap();
    assert_eq!(
        previous,
        original.replace("55", "50").replace(": 8", ": 10")
    );
    f.call("POST","/api/qbit/import",json!({"entries":[{"name":"B","announce_host":"localhost"},{"name":"C","announce_host":"invalid host"}]}),&[],400).await;
    assert_eq!(previous, f.a.config.download().unwrap());
}
#[tokio::test]
async fn login_lockout_and_api_key_rotation() {
    let f = Fixture::new();
    // Low iteration count only for this legacy-hash fixture.
    let hash = pbkdf2::pbkdf2_hmac_array::<sha2::Sha256, 32>(b"password", b"salt", 10);
    f.a.db
        .save(&[
            ("auth_user", "tester"),
            ("auth_method", "forms"),
            (
                "auth_hash",
                &format!("pbkdf2_sha256$10$c2FsdA==${}", STANDARD.encode(hash)),
            ),
        ])
        .unwrap();
    let key = f.a.db.get("api_key").unwrap();
    f.get(&format!("/api/summary?apikey={key}")).await;
    let (headers, _) = f
        .call(
            "POST",
            "/login",
            json!({"username":"tester","password":"password"}),
            &[],
            200,
        )
        .await;
    let cookie = headers["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    f.call("POST", "/api/apikey", V::Null, &[("cookie", cookie)], 200)
        .await;
    f.call(
        "GET",
        &format!("/api/summary?apikey={key}"),
        V::Null,
        &[],
        401,
    )
    .await;
    for _ in 0..5 {
        f.call(
            "POST",
            "/login",
            json!({"username":"tester","password":"bad"}),
            &[],
            401,
        )
        .await;
    }
    f.call(
        "POST",
        "/login",
        json!({"username":"tester","password":"password"}),
        &[],
        429,
    )
    .await;
    f.call("GET", "/api/auth", V::Null, &[("cookie", cookie)], 200)
        .await;
}
#[test]
fn local_midnight_and_due_threshold_tie() {
    let f = Fixture::new();
    let mut cfg = f.a.config.read().unwrap();
    cfg.tz = chrono_tz::America::New_York;
    let now = "2026-10-10T04:01:00Z".parse::<DateTime<Utc>>().unwrap();
    f.a.db
        .record("t", "auth", now - TimeDelta::minutes(2), "manual", None)
        .unwrap();
    let t = Tracker {
        id: "t".into(),
        inactivity_days: 42,
        alert_at_pct: 0.65,
        ..Default::default()
    };
    let r = logic::evaluate(&f.a.db, &cfg, &t, now).unwrap();
    assert_eq!(r["days_since"], 1);
    assert_eq!(r["schedule"][0]["never"], true);
}

#[tokio::test]
async fn scheduled_sync_interval_and_newer_manual_event() {
    let f = Fixture::new();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c = calls.clone();
    let url=mock(Router::new().route("/api/v2/torrents/info",get(move||{
 c.fetch_add(1,std::sync::atomic::Ordering::Relaxed);
 async {Json(json!([{"name":"Activity","tracker":"https://localhost/announce","completion_on":1700000000}]))}
 }))).await;
    f.post(
        "/api/qbit",
        json!({"url":url,"enabled":true,"sync_minutes":10}),
    )
    .await;
    f.post(
        "/api/tracker",
        json!({"name":"T","activity_mode":"download","announce_urls":["localhost"]}),
    )
    .await;
    f.post("/api/mark/t", V::Null).await;
    f.a.db
        .set("last_check", &Utc::now().date_naive().to_string())
        .unwrap();
    scheduler::tick(&f.a).await.unwrap();
    scheduler::tick(&f.a).await.unwrap();
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);
    let old = json!({"at":iso(Utc::now()-TimeDelta::minutes(11))});
    f.a.db.set("qbit_last_sync", &old.to_string()).unwrap();
    scheduler::tick(&f.a).await.unwrap();
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 2);
    assert_eq!(f.get("/api/history/t").await.as_array().unwrap().len(), 1);
    assert_eq!(f.get("/api/status").await[0]["activity_source"], "manual");
    f.post("/api/qbit", json!({"enabled":false})).await;
    f.a.db.del("qbit_last_sync").unwrap();
    scheduler::tick(&f.a).await.unwrap();
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 2);
}
#[tokio::test]
async fn selector_changes_do_not_require_script_update() {
    let f = Fixture::new();
    f.post(
        "/api/settings",
        json!({"status_url":"http://localhost:8080"}),
    )
    .await;
    let empty = f.get("/idlarr.user.js").await;
    assert!(!s(&empty).contains("// @match"));
    f.post("/api/tracker", json!({"name":"Local","host":"localhost"}))
        .await;
    let script = f.get("/idlarr.user.js").await;
    assert!(s(&script).contains("// @version      2.0.2"));
    f.post("/api/limit/local", json!({"auth_sel":"#member"}))
        .await;
    let script = f.get("/idlarr.user.js").await;
    assert!(s(&script).contains("// @version      2.0.2"));
    assert_eq!(
        f.ping(json!({"tracker":"local","kind":"visit"})).await["authSel"],
        "#member"
    );
    f.ping(json!({"tracker":"local","kind":"blind","sel":"#member"}))
        .await;
    assert!(f.post("/api/blind/local", json!({"answer":"no"})).await["blind"].is_null());
    f.ping(json!({"tracker":"local","kind":"blind","sel":"#member"}))
        .await;
    let row = f.post("/api/blind/local", json!({"answer":"yes"})).await;
    assert_eq!(row["auth_sel"], "");
    assert_eq!(row["auth_source"], "manual");
}
