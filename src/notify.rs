use super::*;
use reqwest::RequestBuilder;

pub fn destinations(a: &App) -> Result<Vec<V>> {
    Ok(a.db
        .json("notify_dests")?
        .as_array()
        .cloned()
        .unwrap_or_default())
}
pub fn urls(a: &App) -> Result<Vec<String>> {
    let mut all = a.notify_env.clone();
    for d in destinations(a)? {
        if d["enabled"] != false && !all.iter().any(|v| d["url"] == *v) {
            all.push(s(&d["url"]).into());
        }
    }
    Ok(all)
}
pub fn masked(a: &App) -> Result<V> {
    let mut ds = destinations(a)?;
    for u in &a.notify_env {
        ds.push(json!({"url":u,"enabled":true,"env":true}));
    }
    for d in &mut ds {
        let scheme = s(&d["url"])
            .split("://")
            .next()
            .unwrap_or_default()
            .to_owned();
        d["url"] = json!(format!("{scheme}://••••"));
        d["scheme"] = json!(scheme);
    }
    Ok(json!(ds))
}
pub fn edit(a: &App, id: Option<&str>, body: &V, remove: bool) -> Result<V> {
    let mut ds = destinations(a)?;
    let u = s(&body["url"]).trim();
    if !u.is_empty() {
        request(&a.client, u, "", "", "default")?
            .build()
            .map_err(|_| bad("Invalid notification URL"))?;
        if ds.iter().any(|d| d["url"] == u && d["id"].as_str() != id) {
            return Err(bad("Destination already configured"));
        }
    }
    let key = id
        .map(str::to_owned)
        .unwrap_or_else(|| secret()[..8].into());
    if id.is_none() {
        if u.is_empty() {
            return Err(bad("Destination URL required"));
        }
        ds.push(json!({"id":key,"enabled":true,"name":""}));
    }
    let d = ds.iter_mut().find(|d| d["id"] == key).ok_or_else(missing)?;
    if !u.is_empty() {
        d["url"] = json!(u);
    }
    if let Some(name) = body["name"].as_str() {
        d["name"] = json!(name.trim().chars().take(40).collect::<String>());
    }
    if let Some(enabled) = body["enabled"].as_bool() {
        d["enabled"] = json!(enabled);
    }
    if remove {
        ds.retain(|d| d["id"] != key);
    }
    a.db.set("notify_dests", &json!(ds).to_string())?;
    Ok(json!({"ok":true,"id":key}))
}
fn request(
    c: &reqwest::Client,
    raw: &str,
    title: &str,
    body: &str,
    priority: &str,
) -> Result<RequestBuilder> {
    let invalid = || bad("Invalid notification destination");
    let (scheme, rest) = raw.split_once("://").ok_or_else(invalid)?;
    let message = format!("{title}\n{body}");
    let level = match priority {
        "urgent" => 5,
        "high" => 4,
        _ => 3,
    };
    let split = |ch| {
        rest.split_once(ch)
            .filter(|(a, b)| !a.is_empty() && !b.is_empty())
            .ok_or_else(invalid)
    };
    Ok(match scheme {
        "discord" => {
            split('/')?;
            c.post(format!("https://discord.com/api/webhooks/{rest}"))
                .json(&json!({"content":message}))
        }
        "tgram" => {
            let (token, chat) = split('/')?;
            c.post(format!("https://api.telegram.org/bot{token}/sendMessage"))
                .json(&json!({"chat_id":chat,"text":message}))
        }
        "pover" => {
            let (user, token) = split('@')?;
            c.post("https://api.pushover.net/1/messages.json").form(&[
                ("user", user),
                ("token", token),
                ("title", title),
                ("message", body),
                ("priority", if level > 3 { "1" } else { "0" }),
            ])
        }
        "ntfy" | "ntfys" | "gotify" | "gotifys" | "webhook" | "webhooks" | "http" | "https"
        | "apprise" | "apprises" => {
            let proto = if scheme.ends_with('s') {
                "https"
            } else {
                "http"
            };
            let mut url = config::http(&format!("{proto}://{rest}"))?;
            match scheme {
                "ntfy" | "ntfys" => {
                    if !rest.contains('/') {
                        url = config::http(&format!("https://ntfy.sh/{rest}"))?;
                    }
                    if url.path() == "/" {
                        return Err(invalid());
                    }
                    let token = url
                        .query_pairs()
                        .find(|(k, _)| k == "token")
                        .map(|(_, v)| v.into_owned());
                    url.set_query(None);
                    let mut r = c
                        .post(url)
                        .header("Title", title.replace(['\n', '\r'], " "))
                        .header("Priority", level.to_string())
                        .body(body.to_owned());
                    if let Some(token) = token {
                        r = r.bearer_auth(token);
                    }
                    r
                }
                "gotify" | "gotifys" => {
                    let (prefix, token) = url
                        .path()
                        .rsplit_once('/')
                        .filter(|(_, t)| !t.is_empty())
                        .ok_or_else(invalid)?;
                    let token = token.to_owned();
                    url.set_path(&format!("{prefix}/message"));
                    c.post(url)
                        .header("X-Gotify-Key", token)
                        .json(&json!({"title":title,"message":body,"priority":level}))
                }
                "apprise" | "apprises" => {
                    if !url.path().contains("/notify/") {
                        let key = url.path().trim_matches('/');
                        url.set_path(&format!("/notify/{key}"));
                    }
                    c.post(url).json(&json!({"title":title,"body":body,"type":match level{5=>"failure",4=>"warning",_=>"info"}}))
                }
                _ => c
                    .post(url)
                    .json(&json!({"title":title,"body":body,"priority":priority})),
            }
        }
        _ => return Err(bad("Unsupported notification scheme")),
    })
}
#[derive(Default)]
pub struct Delivery {
    pub delivered: usize,
    pub failures: Vec<String>,
}
impl Delivery {
    pub fn result(&self) -> Result<usize> {
        if !self.failures.is_empty() {
            return Err(upstream(&format!(
                "{} delivered, {} failed ({})",
                self.delivered,
                self.failures.len(),
                self.failures.join(", ")
            )));
        }
        if self.delivered == 0 {
            return Err(bad("No destinations configured"));
        }
        Ok(self.delivered)
    }
}
pub async fn send(a: &App, urls: Vec<String>, title: &str, body: &str, priority: &str) -> Delivery {
    let mut report = Delivery::default();
    for url in &urls {
        let scheme = url
            .split_once("://")
            .map(|(s, _)| s)
            .filter(|s| {
                matches!(
                    *s,
                    "discord"
                        | "tgram"
                        | "pover"
                        | "ntfy"
                        | "ntfys"
                        | "gotify"
                        | "gotifys"
                        | "webhook"
                        | "webhooks"
                        | "http"
                        | "https"
                        | "apprise"
                        | "apprises"
                )
            })
            .unwrap_or("unknown");
        let error = match request(&a.client, url, title, body, priority) {
            Ok(req) => match req.send().await {
                Ok(r) if r.status().is_success() => {
                    report.delivered += 1;
                    continue;
                }
                Ok(r) => format!("HTTP {}", r.status().as_u16()),
                Err(_) => "network error".into(),
            },
            Err(_) => "invalid destination".into(),
        };
        report.failures.push(format!("{scheme}: {error}"));
    }
    report
}
pub async fn test(a: &App, id: Option<&str>) -> Result<V> {
    let urls = if let Some(id) = id {
        let d = destinations(a)?
            .into_iter()
            .find(|d| d["id"] == id)
            .ok_or_else(missing)?;
        vec![s(&d["url"]).into()]
    } else {
        urls(a)?
    };
    let n = send(
        a,
        urls,
        "Idlarr test",
        "If you can read this, Idlarr can reach you.",
        "default",
    )
    .await
    .result()?;
    Ok(json!({"ok":true,"destinations":n}))
}

#[cfg(test)]
#[test]
fn provider_requests_are_native_posts() {
    let c = client(false).unwrap();
    for (input, endpoint) in [
        ("ntfy://topic", "https://ntfy.sh/topic"),
        ("ntfy://localhost/topic", "http://localhost/topic"),
        (
            "ntfys://localhost/topic?token=token",
            "https://localhost/topic",
        ),
        (
            "discord://123/key",
            "https://discord.com/api/webhooks/123/key",
        ),
        (
            "tgram://token/chat",
            "https://api.telegram.org/bottoken/sendMessage",
        ),
        (
            "pover://user@token",
            "https://api.pushover.net/1/messages.json",
        ),
        ("gotify://localhost/token", "http://localhost/message"),
        (
            "gotifys://localhost/prefix/token",
            "https://localhost/prefix/message",
        ),
        ("http://localhost/notify", "http://localhost/notify"),
        ("https://localhost/notify", "https://localhost/notify"),
        ("webhook://localhost/notify", "http://localhost/notify"),
        ("webhooks://localhost/notify", "https://localhost/notify"),
        ("apprise://localhost/key", "http://localhost/notify/key"),
        ("apprises://localhost/key", "https://localhost/notify/key"),
    ] {
        let req = request(&c, input, "title", "body", "urgent")
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(req.url().as_str(), endpoint);
        assert_eq!(req.method(), "POST");
        assert!(req.body().is_some());
    }
}
