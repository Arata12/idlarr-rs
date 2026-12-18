use super::*;
use std::collections::HashSet;
pub(crate) fn same_site(a: &str, b: &str) -> bool {
    !a.is_empty()
        && !b.is_empty()
        && (a == b || a.ends_with(&format!(".{b}")) || b.ends_with(&format!(".{a}")))
}
pub async fn import(a: &App, p: &V) -> Result<V> {
    if let Some(keep) = p["set_remember"].as_bool() {
        let removed = !keep && !a.db.get("import_key")?.is_empty();
        if !keep {
            a.db.del("import_key")?;
        }
        a.db.set("import_remember", if keep { "1" } else { "0" })?;
        return Ok(json!({"ok":true,"removed":removed,"remembered":keep}));
    }
    let src = s(&p["source"]);
    let base = s(&p["url"]).trim().trim_end_matches('/');
    config::base(base)?;
    let mut key = s(&p["api_key"]).trim().to_owned();
    if key.is_empty()
        && a.db.get("import_source")? == src
        && a.db.get("import_url")?.trim_end_matches('/') == base
    {
        key = a.db.get("import_key")?;
    }
    if key.is_empty() {
        return Err(bad("API key required"));
    }
    let requested = p["protocols"].as_array();
    if requested.is_some_and(Vec::is_empty) {
        return Err(bad("Select a protocol"));
    }
    let req = match src {
        "prowlarr" => a
            .client
            .get(format!("{base}/api/v1/indexer"))
            .header("X-Api-Key", &key),
        "jackett" => a
            .client
            .get(format!("{base}/api/v2.0/indexers"))
            .query(&[("configured", "true"), ("apikey", key.as_str())]),
        _ => return Err(bad("Choose Prowlarr or Jackett")),
    };
    let fail = |_| upstream("Cannot fetch indexers. Check the address and API key.");
    let data: Vec<V> = req
        .send()
        .await
        .map_err(fail)?
        .error_for_status()
        .map_err(fail)?
        .json()
        .await
        .map_err(fail)?;
    let keep = p["remember"] != false;
    a.db.save(&[
        ("import_source", src),
        ("import_url", base),
        ("import_key", if keep { &key } else { "" }),
        ("import_remember", if keep { "1" } else { "0" }),
    ])?;
    let cfg = a.config.read()?;
    let mut candidates = vec![];
    let mut seen = HashSet::new();
    let mut found = 0;
    for item in data {
        let jack = src == "jackett";
        if jack && item["configured"] == false {
            continue;
        }
        let protocol = if jack {
            "torrent".into()
        } else {
            item["protocol"]
                .as_str()
                .unwrap_or("torrent")
                .to_lowercase()
        };
        let privacy = s(&item[if jack { "type" } else { "privacy" }])
            .to_lowercase()
            .replace(['-', '_'], "");
        if !match protocol.as_str() {
            "torrent" => matches!(privacy.as_str(), "private" | "semiprivate"),
            "usenet" => privacy != "public",
            _ => false,
        } {
            continue;
        }
        found += 1;
        if requested.is_some_and(|ps| !ps.contains(&json!(protocol))) {
            continue;
        }
        let name = s(&item["name"]).trim();
        let id = config::slug(name);
        if id.is_empty() || !seen.insert(id.clone()) {
            continue;
        }
        let raw = if jack {
            s(&item["site_link"])
        } else {
            item["indexerUrls"][0]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    item["fields"]
                        .as_array()?
                        .iter()
                        .find(|f| f["name"] == "baseUrl")?["value"]
                        .as_str()
                })
                .unwrap_or_default()
        };
        let (url, host) = if let Ok(mut u) = config::http(raw) {
            let host = config::host(&u);
            let h = host.strip_prefix("api.").unwrap_or(&host);
            let _ = u.set_host(Some(h));
            u.set_query(None);
            u.set_fragment(None);
            (u.to_string(), h.to_owned())
        } else {
            Default::default()
        };
        let skip = if cfg.trackers.iter().any(|t| {
            id == t.id
                || same_site(&t.host, &host)
                || t.extra_hosts.iter().any(|h| same_site(h, &host))
        }) {
            "already configured"
        } else if host.is_empty() {
            "no usable URL"
        } else {
            ""
        };
        candidates.push(
            json!({"id":id,"name":name,"url":url,"host":host,"skip":skip,"protocol":protocol}),
        );
    }
    if !yes(&p["apply"]) {
        return Ok(json!({"source":src,"found":found,"candidates":candidates}));
    }
    let (mut added, mut skipped, mut failed) = (vec![], vec![], vec![]);
    for c in candidates {
        if c["skip"] != "" {
            skipped.push(c["id"].clone());
            continue;
        }
        match a.config.edit(|doc|config::add(doc,json!({"id":c["id"],"name":c["name"],"url":c["url"],"inactivity_days":30,"verified":false}))){
 Ok(id)=>added.push(id),Err(e)=>failed.push(json!({"id":c["id"],"error":e.1}))
 }
    }
    Ok(json!({"source":src,"added":added,"skipped":skipped,"failed":failed}))
}
