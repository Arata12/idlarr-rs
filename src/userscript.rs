use super::*;
use sha2::{Digest, Sha256};
const TEMPLATE: &str = include_str!("../idlarr.user.js");
pub fn link(a: &App, cfg: &Config) -> String {
    script_url(cfg, &a.token.read().unwrap())
}
pub fn script_url(cfg: &Config, token: &str) -> String {
    let base = cfg.defaults.status_url.trim_end_matches('/');
    if base.is_empty() {
        return String::new();
    }
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("token", token)
        .finish();
    format!("{base}/idlarr.user.js?{query}")
}
pub fn digest(a: &App, cfg: &Config) -> String {
    script_digest(cfg, &link(a, cfg))
}
fn script_digest(cfg: &Config, link: &str) -> String {
    let sites = cfg
        .trackers
        .iter()
        .filter(|t| !t.host.is_empty() || !t.extra_hosts.is_empty())
        .map(|t| (&t.host, &t.extra_hosts, &t.id))
        .collect::<Vec<_>>();
    hex::encode(Sha256::digest(format!(
        "{TEMPLATE}{}{}",
        link,
        json!(sites)
    )))
}
pub fn render(a: &App) -> Result<String> {
    let cfg = a.config.read()?;
    let base = cfg.defaults.status_url.trim_end_matches('/');
    if base.is_empty() {
        return Err(bad("Set the status page URL in General first"));
    }
    let u = config::http(base)?;
    let token = a.token.read().unwrap();
    let link = script_url(&cfg, &token);
    let digest = script_digest(&cfg, &link);
    let mut rev = a.db.get("userscript_rev")?.parse::<u64>().unwrap_or(0);
    if a.db.get("userscript_hash")? != digest {
        rev += 1;
        a.db.save(&[
            ("userscript_hash", &digest),
            ("userscript_rev", &rev.to_string()),
        ])?;
    }
    let hosts = |t: &&Tracker| {
        std::iter::once(&t.host)
            .chain(&t.extra_hosts)
            .filter(|h| !h.is_empty())
            .cloned()
            .collect::<Vec<_>>()
    };
    let mut trackers = cfg
        .trackers
        .iter()
        .filter(|t| !t.host.is_empty() || !t.extra_hosts.is_empty())
        .collect::<Vec<_>>();
    trackers
        .sort_by_key(|t| std::cmp::Reverse(hosts(t).iter().map(String::len).max().unwrap_or(0)));
    let mut matches = trackers
        .iter()
        .flat_map(hosts)
        .map(|h| format!("// @match        *://*.{h}/*"))
        .collect::<Vec<_>>()
        .join("\n");
    if matches.is_empty() {
        matches = "// @exclude      *".into();
    }
    let sites = trackers
        .iter()
        .map(|t| {
            let hs = hosts(t);
            let primary = hs.first().cloned().unwrap_or_default();
            json!({"id":t.id,"host":primary,"hosts":hs,"authSel":t.auth_sel})
        })
        .collect::<Vec<_>>();
    let connection = format!(
        "// @updateURL    {link}\n// @downloadURL  {link}\n// @connect      {}",
        u.host_str().unwrap_or_default()
    );
    Ok(TEMPLATE
        .replace("{{VERSION}}", &format!("2.0.{rev}"))
        .replace("// {{MATCHES}}", &matches)
        .replace("// {{CONNECTION}}", &connection)
        .replace(
            "\"{{ENDPOINT}}\"",
            &json!(format!("{base}/ping")).to_string(),
        )
        .replace("\"{{TOKEN}}\"", &json!(*token).to_string())
        .replace("[/*SITES*/]", &json!(sites).to_string()))
}
