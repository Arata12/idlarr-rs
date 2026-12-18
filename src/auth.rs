use super::*;
use axum::{
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, header},
    middleware::Next,
    response::Redirect,
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::{collections::HashMap, net::SocketAddr, time::Instant};
use subtle::ConstantTimeEq;

pub type Failures = HashMap<String, (u32, Instant)>;
pub fn reset(db: &Db) -> Result<()> {
    db.save(&[
        ("auth_method", "none"),
        ("auth_user", ""),
        ("auth_hash", ""),
        ("session_secret", &secret()),
    ])
}
pub fn method(db: &Db) -> Result<String> {
    Ok(fallback(db.get("auth_method")?, "none"))
}
pub fn info(db: &Db) -> Result<V> {
    Ok(json!({"method":method(db)?,"user":db.get("auth_user")?}))
}
fn same(a: &str, b: &str) -> bool {
    !a.is_empty() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}
fn hash(pw: &str) -> String {
    let salt = rand::random::<[u8; 16]>();
    let key = pbkdf2::pbkdf2_hmac_array::<Sha256, 32>(pw.as_bytes(), &salt, 600000);
    format!(
        "pbkdf2_sha256$600000${}${}",
        STANDARD.encode(salt),
        STANDARD.encode(key)
    )
}
fn verify(pw: &str, encoded: &str) -> bool {
    let fields = encoded.split('$').collect::<Vec<_>>();
    let ["pbkdf2_sha256", rounds, salt, digest] = fields.as_slice() else {
        return false;
    };
    let (Ok(n), Ok(salt)) = (rounds.parse(), STANDARD.decode(salt)) else {
        return false;
    };
    same(
        &STANDARD.encode(pbkdf2::pbkdf2_hmac_array::<Sha256, 32>(
            pw.as_bytes(),
            &salt,
            n,
        )),
        digest,
    )
}
fn sign(db: &Db, raw: &str) -> Result<String> {
    let mut mac = Hmac::<Sha256>::new_from_slice(db.get("session_secret")?.as_bytes()).unwrap();
    mac.update(raw.as_bytes());
    Ok(hex::encode(mac.finalize().into_bytes()))
}
fn session(db: &Db, cookie: &str) -> Result<bool> {
    let Some((raw, sig)) = cookie.split_once('.') else {
        return Ok(false);
    };
    if !same(sig, &sign(db, raw)?) {
        return Ok(false);
    }
    let data: V = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(raw).unwrap_or_default())
        .unwrap_or_default();
    Ok(data["exp"].as_i64().unwrap_or(0) > Utc::now().timestamp()
        && data["u"] == db.get("auth_user")?)
}
fn cookie(db: &Db, headers: &HeaderMap, mut res: Response, clear: bool) -> Result<Response> {
    let raw = URL_SAFE_NO_PAD
        .encode(json!({"u":db.get("auth_user")?,"exp":Utc::now().timestamp()+2592000}).to_string());
    let value = if clear {
        String::new()
    } else {
        format!("{raw}.{}", sign(db, &raw)?)
    };
    let secure = if header_value(headers, "x-forwarded-proto") == "https" {
        "; Secure"
    } else {
        ""
    };
    res.headers_mut().insert(
        header::SET_COOKIE,
        format!(
            "idlarr_session={value}; Path=/; Max-Age={}; HttpOnly; SameSite=Lax{secure}",
            if clear { 0 } else { 2592000 }
        )
        .parse()
        .unwrap(),
    );
    Ok(res)
}
fn header_value<'a>(headers: &'a HeaderMap, k: &str) -> &'a str {
    headers.get(k).and_then(|v| v.to_str().ok()).unwrap_or("")
}
fn ip(req: &Request) -> String {
    client_ip(
        req,
        matches!(var("IDLARR_TRUST_PROXY").as_str(), "1" | "true" | "yes"),
    )
}
pub(crate) fn client_ip(req: &Request, trust_proxy: bool) -> String {
    if trust_proxy {
        for key in ["x-forwarded-for", "x-real-ip"] {
            if let Some(addr) = header_value(req.headers(), key)
                .split(',')
                .find_map(|v| v.trim().parse::<std::net::IpAddr>().ok())
            {
                return addr.to_string();
            }
        }
    }
    req.extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|x| x.0.ip().to_string())
        .unwrap_or_default()
}
async fn check(a: &App, ip: String, user: &str, pw: &str) -> Result<bool> {
    {
        let mut f = a.failures.lock().unwrap();
        f.retain(|_, (_, at)| at.elapsed().as_secs() < 300);
        if f.get(&ip).is_some_and(|(n, _)| *n >= 5) {
            return Err(Error(
                StatusCode::TOO_MANY_REQUESTS,
                "Try again in five minutes".into(),
            ));
        }
    }
    let encoded = a.db.get("auth_hash")?;
    let pw = pw.to_owned();
    let valid = tokio::task::spawn_blocking(move || verify(&pw, &encoded))
        .await
        .unwrap_or(false)
        && same(user, &a.db.get("auth_user")?);
    let mut f = a.failures.lock().unwrap();
    if valid {
        f.remove(&ip);
    } else {
        let e = f.entry(ip).or_insert((0, Instant::now()));
        e.0 += 1;
        e.1 = Instant::now();
    }
    Ok(valid)
}
async fn allowed(
    a: &App,
    uri: &axum::http::Uri,
    headers: &HeaderMap,
    get: bool,
    peer: String,
    method: &str,
) -> Result<bool> {
    let path = uri.path();
    let auth = header_value(headers, "authorization");
    let bearer = same(auth, &format!("Bearer {}", a.token.read().unwrap()));
    if path == "/ping" {
        return Ok(bearer);
    }
    if path == "/api/test-notify" && bearer {
        return Ok(true);
    }
    if method == "none" {
        return Ok(true);
    }
    let args = url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes())
        .into_owned()
        .collect::<HashMap<_, _>>();
    if path == "/idlarr.user.js"
        && args
            .get("token")
            .is_some_and(|v| same(v, &a.token.read().unwrap()))
    {
        return Ok(true);
    }
    if get && (matches!(path, "/api/status" | "/api/summary") || path.starts_with("/api/history/"))
    {
        let key = a.db.get("api_key")?;
        if same(header_value(headers, "x-api-key"), &key)
            || args.get("apikey").is_some_and(|v| same(v, &key))
        {
            return Ok(true);
        }
    }
    if let Some(c) = header_value(headers, "cookie")
        .split(';')
        .find_map(|c| c.trim().strip_prefix("idlarr_session="))
        && session(&a.db, c)?
    {
        return Ok(true);
    }
    if let Some(encoded) = auth.strip_prefix("Basic ")
        && let Ok(bytes) = STANDARD.decode(encoded)
        && let Ok(raw) = String::from_utf8(bytes)
        && let Some((user, pw)) = raw.split_once(':')
    {
        return check(a, peer, user, pw).await;
    }
    Ok(false)
}
#[derive(Clone)]
pub struct ReadOnly;
pub async fn gate(State(a): State<App>, mut req: Request, next: Next) -> Result<Response> {
    let path = req.uri().path();
    if !matches!(path, "/healthz" | "/logout") && !(path == "/login" && req.method() == "POST") {
        let m = method(&a.db)?;
        let granted = allowed(
            &a,
            req.uri(),
            req.headers(),
            req.method() == "GET",
            ip(&req),
            &m,
        )
        .await?;
        if path == "/login" {
            if granted {
                return Ok(Redirect::to("/").into_response());
            }
        } else if !granted {
            if path == "/" && m == "forms" {
                return Ok(Redirect::to("/login").into_response());
            }
            let mut r =
                Error(StatusCode::UNAUTHORIZED, "Authentication required".into()).into_response();
            if m == "basic" && path != "/ping" {
                r.headers_mut().insert(
                    header::WWW_AUTHENTICATE,
                    "Basic realm=\"Idlarr\"".parse().unwrap(),
                );
            }
            return Ok(r);
        }
    }
    if path == "/api/status"
        && (req.headers().contains_key("x-api-key")
            || url::form_urlencoded::parse(req.uri().query().unwrap_or("").as_bytes())
                .any(|(key, _)| key == "apikey"))
    {
        req.extensions_mut().insert(ReadOnly);
    }
    let mut r = next.run(req).await;
    r.headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    Ok(r)
}
pub async fn login(State(a): State<App>, req: Request) -> Result<Response> {
    let peer = ip(&req);
    let headers = req.headers().clone();
    let form =
        header_value(&headers, "content-type").starts_with("application/x-www-form-urlencoded");
    let bytes = axum::body::to_bytes(req.into_body(), 16384)
        .await
        .map_err(|_| bad("Invalid request"))?;
    let v: V = if form {
        json!(
            url::form_urlencoded::parse(&bytes)
                .into_owned()
                .collect::<HashMap<_, _>>()
        )
    } else {
        serde_json::from_slice(&bytes).map_err(|_| bad("Invalid login"))?
    };
    if method(&a.db)? == "none" {
        return Err(bad("No login configured"));
    }
    if !check(&a, peer, s(&v["username"]), s(&v["password"])).await? {
        if form {
            return Ok((
                StatusCode::UNAUTHORIZED,
                ui::login(&a, "Wrong username or password")?,
            )
                .into_response());
        }
        return Err(Error(
            StatusCode::UNAUTHORIZED,
            "Wrong username or password".into(),
        ));
    }
    cookie(
        &a.db,
        &headers,
        if form {
            Redirect::to("/").into_response()
        } else {
            Json(json!({"ok":true})).into_response()
        },
        false,
    )
}
pub async fn logout(State(a): State<App>, headers: HeaderMap) -> Result<Response> {
    cookie(
        &a.db,
        &headers,
        Json(json!({"ok":true})).into_response(),
        true,
    )
}
pub async fn configure(
    State(a): State<App>,
    headers: HeaderMap,
    Json(v): Json<V>,
) -> Result<Response> {
    let method = s(&v["method"]);
    let user = s(&v["username"]).trim();
    let pw = s(&v["password"]).to_owned();
    let old = a.db.get("auth_hash")?;
    let current = s(&v["current_password"]).to_owned();
    if !old.is_empty()
        && !tokio::task::spawn_blocking(move || verify(&current, &old))
            .await
            .unwrap_or(false)
    {
        return Err(Error(
            StatusCode::FORBIDDEN,
            "Current password is wrong".into(),
        ));
    }
    if method == "none" {
        reset(&a.db)?;
    } else {
        if !matches!(method, "forms" | "basic")
            || user.is_empty()
            || user.len() > 64
            || user.contains(':')
            || pw.chars().count() < 8
        {
            return Err(bad(
                "Choose forms or basic, a valid username and at least 8 password characters",
            ));
        }
        let hashed = tokio::task::spawn_blocking(move || hash(&pw))
            .await
            .map_err(|_| bad("Password hashing failed"))?;
        a.db.save(&[
            ("auth_method", method),
            ("auth_user", user),
            ("auth_hash", &hashed),
            ("session_secret", &secret()),
        ])?;
    }
    cookie(
        &a.db,
        &headers,
        Json(info(&a.db)?).into_response(),
        method == "none",
    )
}
