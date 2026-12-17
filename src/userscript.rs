use super::*;
use sha2::{Digest, Sha256};
const TEMPLATE: &str = include_str!("../idlarr.user.js");
pub fn link(a: &App, cfg: &Config) -> String {
    let base = cfg.defaults.status_url.trim_end_matches('/');
    if base.is_empty() {
        return String::new();
    }
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("token", &a.token)
        .finish();
    format!("{base}/idlarr.user.js?{query}")
}
pub fn digest(a: &App, cfg: &Config) -> String {
    let sites = cfg
        .trackers
        .iter()
        .filter(|t| !t.host.is_empty())
        .map(|t| (&t.host, &t.id))
        .collect::<Vec<_>>();
    hex::encode(Sha256::digest(format!(
        "{TEMPLATE}{}{}",
        link(a, cfg),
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
    let link = link(a, &cfg);
    let digest = digest(a, &cfg);
    let mut rev = a.db.get("userscript_rev")?.parse::<u64>().unwrap_or(0);
    if a.db.get("userscript_hash")? != digest {
        rev += 1;
        a.db.save(&[
            ("userscript_hash", &digest),
            ("userscript_rev", &rev.to_string()),
        ])?;
    }
    let mut trackers = cfg
        .trackers
        .iter()
        .filter(|t| !t.host.is_empty())
        .collect::<Vec<_>>();
    trackers.sort_by_key(|t| std::cmp::Reverse(t.host.len()));
    let mut matches = trackers
        .iter()
        .map(|t| format!("// @match        *://*.{}/*", t.host))
        .collect::<Vec<_>>()
        .join("\n");
    if matches.is_empty() {
        matches = "// @exclude      *".into();
    }
    let sites = trackers
        .iter()
        .map(|t| json!({"id":t.id,"host":t.host,"authSel":t.auth_sel}))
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
        .replace("\"{{TOKEN}}\"", &json!(a.token).to_string())
        .replace("[/*SITES*/]", &json!(sites).to_string()))
}
