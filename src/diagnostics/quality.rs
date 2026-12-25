//! Only the hub holds vendor credentials. Store named evidence, never the raw
//! upstream response, reverse DNS, IP addresses in URLs, or request errors.
use super::*;
use reqwest::{Client, RequestBuilder};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{Mutex, OnceCell, Semaphore};

type Results = BTreeMap<String, Value>;
type Entry = (Instant, Arc<OnceCell<Results>>);
#[derive(Default)]
pub struct Cache(Mutex<BTreeMap<(u64, IpAddr), Entry>>);
static SLOTS: Semaphore = Semaphore::const_new(6);
pub const KEYS: [&str; 2] = ["ipapi", "abuseipdb"];

fn unavailable(reason: &str) -> Value {
    json!({"status":"unknown","reason":reason})
}
async fn get(request: RequestBuilder) -> Option<Value> {
    let mut res = request.send().await.ok()?.error_for_status().ok()?;
    let mut bytes = vec![];
    while let Some(chunk) = res.chunk().await.ok()? {
        if bytes.len() + chunk.len() > 128 * 1024 {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).ok()
}
fn fields(data: &Value, paths: &[(&str, &str)]) -> Value {
    let mut out = json!({});
    for (name, path) in paths {
        match data.pointer(path) {
            Some(Value::String(s)) if !s.is_empty() && s.len() <= 256 && s.parse::<IpAddr>().is_err() => {
                out[name] = crate::db::reported_text(s, 80).into();
            }
            Some(v) if v.is_boolean() || v.is_number() => out[name] = v.clone(),
            _ => {}
        }
    }
    if out == json!({}) {
        return unavailable("no_signal");
    }
    out["status"] = "observed".into();
    out
}

// IPv4 address lists with a 127.0.0.2 positive response. Check both
// control addresses before trusting a resolver for a zone (RFC 5782).
const LISTS: [&str; 8] = [
    "bl.spamcop.net",
    "psbl.surriel.com",
    "dnsbl-1.uceprotect.net",
    "truncate.gbudb.net",
    "bl.blocklist.de",
    "bl.0spam.org",
    "bl.nordspam.com",
    "all.s5h.net",
];
const RESOLVERS: [&str; 2] = ["https://dns.google/resolve", "https://cloudflare-dns.com/dns-query"];
type Health = Mutex<Option<(Instant, bool)>>;
static HEALTH: [[Health; 2]; LISTS.len()] = [const { [const { Mutex::const_new(None) }; 2] }; LISTS.len()];
static DNS_SLOTS: Semaphore = Semaphore::const_new(12);

fn dnsbl(data: &Value, name: &str) -> Option<bool> {
    if data["TC"] == true {
        return None;
    }
    let matches_name = |row: &Value| {
        row["type"] == 1
            && row["name"].as_str().is_some_and(|s| s.trim_end_matches('.').eq_ignore_ascii_case(name))
    };
    if !matches_name(&data["Question"][0]) {
        return None;
    }
    match data["Status"].as_i64()? {
        3 if data["Answer"].is_null() || data["Answer"].as_array().is_some_and(Vec::is_empty) => Some(false),
        0 => {
            let rows = data["Answer"].as_array()?;
            (!rows.is_empty() && rows.iter().all(|r| matches_name(r) && r["data"] == "127.0.0.2"))
                .then_some(true)
        }
        _ => None,
    }
}

async fn resolve(client: &Client, endpoint: &str, name: String) -> Option<bool> {
    let _slot = DNS_SLOTS.acquire().await.ok()?;
    let req = client
        .get(endpoint)
        .header("accept", "application/dns-json")
        .query(&[("name", name.as_str()), ("type", "A")])
        .timeout(Duration::from_secs(4));
    dnsbl(&get(req).await?, &name)
}

async fn listed(client: &Client, index: usize, reverse: &str) -> Option<bool> {
    let zone = LISTS[index];
    for (i, endpoint) in RESOLVERS.iter().enumerate() {
        let healthy = {
            let mut state = HEALTH[index][i].lock().await;
            match *state {
                Some((at, ok)) if at.elapsed() < Duration::from_secs(if ok { 3600 } else { 300 }) => ok,
                _ => {
                    let (positive, negative) = tokio::join!(
                        resolve(client, endpoint, format!("2.0.0.127.{zone}")),
                        resolve(client, endpoint, format!("1.0.0.127.{zone}"))
                    );
                    let ok = positive == Some(true) && negative == Some(false);
                    *state = Some((Instant::now(), ok));
                    ok
                }
            }
        };
        if healthy {
            if let Some(hit) = resolve(client, endpoint, format!("{reverse}.{zone}")).await {
                return Some(hit);
            }
        }
    }
    None
}

fn aggregate(rows: BTreeMap<&str, Option<bool>>) -> Value {
    let hits = rows.values().filter(|v| **v == Some(true)).count();
    let checked = rows.values().flatten().count();
    let status = if hits > 0 {
        "listed"
    } else if checked == LISTS.len() {
        "clear"
    } else {
        "unknown"
    };
    let mut out = json!({"status":status,"sources":rows,"checked":checked,"hits":hits});
    if status == "unknown" {
        out["reason"] = "dns_error".into();
    }
    out
}

async fn blacklist_lookup(client: &Client, ip: std::net::Ipv4Addr) -> Value {
    let [a, b, c, d] = ip.octets();
    let reverse = format!("{d}.{c}.{b}.{a}");
    let mut work = tokio::task::JoinSet::new();
    let mut rows = BTreeMap::new();
    for (index, zone) in LISTS.iter().enumerate() {
        rows.insert(*zone, None);
        let client = client.clone();
        let reverse = reverse.clone();
        work.spawn(async move { (index, listed(&client, index, &reverse).await) });
    }
    let _ = tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(Ok((index, hit))) = work.join_next().await {
            rows.insert(LISTS[index], hit);
        }
    })
    .await;
    aggregate(rows)
}

async fn query(app: &App, cfg: &Config, ip: IpAddr) -> Results {
    let mut results = Results::new();
    let Ok(_permit) = SLOTS.acquire().await else { return results };
    let Ok(client) =
        Client::builder().timeout(Duration::from_secs(8)).redirect(reqwest::redirect::Policy::none()).build()
    else {
        return results;
    };
    let api_key = app.db.get("diagnostic_ipapi").unwrap_or_default();
    let abuse_key = app.db.get("diagnostic_abuseipdb").unwrap_or_default();
    let ipwho = async {
        let Some(d) =
            get(client.get(format!("https://ipwho.is/{ip}"))).await.filter(|d| d["success"] == true)
        else {
            return unavailable("provider");
        };
        fields(
            &d,
            &[
                ("asn", "/connection/asn"),
                ("organization", "/connection/org"),
                ("isp", "/connection/isp"),
                ("country", "/country_code"),
                ("city", "/city"),
                ("region", "/region"),
            ],
        )
    };
    let ipapi = async {
        let mut req = client.get("https://api.ipapi.is/").query(&[("q", ip.to_string())]);
        if !api_key.is_empty() {
            req = req.bearer_auth(&api_key)
        }
        let Some(d) = get(req).await else { return unavailable("provider") };
        let mut v = fields(
            &d,
            &[
                ("asn", "/asn/asn"),
                ("asn_name", "/asn/org"),
                ("organization", "/company/name"),
                ("company_type", "/company/type"),
                ("usage", "/asn/type"),
                ("asn_abuse", "/asn/abuser_score"),
                ("company_abuse", "/company/abuser_score"),
                ("country", "/location/country_code"),
                ("city", "/location/city"),
                ("registration", "/rir"),
                ("asn_country", "/asn/country"),
                ("vpn", "/is_vpn"),
                ("proxy", "/is_proxy"),
                ("tor", "/is_tor"),
                ("datacenter", "/is_datacenter"),
                ("abuser", "/is_abuser"),
                ("crawler", "/is_crawler"),
                ("mobile", "/is_mobile"),
            ],
        );
        if d["asn"].is_string() || d["company"].is_string() {
            v = fields(
                &d,
                &[("asn", "/asn"), ("organization", "/company"), ("country", "/country"), ("city", "/city")],
            );
        }
        v
    };
    let abuse = async {
        if abuse_key.is_empty() {
            return None;
        }
        let req = client
            .get("https://api.abuseipdb.com/api/v2/check")
            .header("Key", abuse_key)
            .header("Accept", "application/json")
            .query(&[("ipAddress", ip.to_string())]);
        Some(match get(req).await {
            Some(d) => fields(
                &d,
                &[
                    ("score", "/data/abuseConfidenceScore"),
                    ("reports", "/data/totalReports"),
                    ("isp", "/data/isp"),
                    ("usage", "/data/usageType"),
                    ("country", "/data/countryCode"),
                    ("tor", "/data/isTor"),
                ],
            ),
            None => unavailable("provider"),
        })
    };
    let blacklist = async {
        if !cfg.blacklist {
            return None;
        }
        let IpAddr::V4(v4) = ip else { return Some(unavailable("ipv6_unsupported")) };
        Some(blacklist_lookup(&client, v4).await)
    };
    // When only the blacklist is selected, do not poll the other HTTP futures.
    let bl = if cfg.extra_sources {
        let (who, api, abuse, bl) = tokio::join!(ipwho, ipapi, abuse, blacklist);
        results.insert("ipwho".into(), who);
        results.insert("ipapi".into(), api);
        if let Some(v) = abuse {
            results.insert("abuseipdb".into(), v);
        }
        bl
    } else {
        blacklist.await
    };
    if let Some(v) = bl {
        results.insert("blacklist".into(), v);
    }
    results
}

pub async fn lookup(app: &App, cfg: &Config, ip: Option<IpAddr>) -> Results {
    let Some(ip) = ip else {
        let mut results = Results::new();
        for key in ["ipwho", "ipapi", "abuseipdb", "blacklist"] {
            if key != "blacklist" && !cfg.extra_sources
                || key == "blacklist" && !cfg.blacklist
                || key == "abuseipdb" && app.db.get("diagnostic_abuseipdb").unwrap_or_default().is_empty()
            {
                continue;
            }
            results.insert(key.into(), unavailable("no_exit"));
        }
        return results;
    };
    let cell = {
        let mut cache = app.diagnostic_cache.0.lock().await;
        cache.retain(|_, (start, _)| start.elapsed() < Duration::from_secs(300));
        if cache.len() >= 1024 {
            cache.pop_first();
        }
        cache.entry((cfg.revision, ip)).or_insert_with(|| (Instant::now(), Arc::default())).1.clone()
    };
    cell.get_or_init(|| query(app, cfg, ip)).await.clone()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_positive_dnsbl_answers_count() {
        let mut d = json!({"Status":3,"Question":[{"name":"example.org.","type":1}]});
        assert_eq!(dnsbl(&d, "example.org"), Some(false));
        d["Status"] = 0.into();
        d["Answer"] = json!([{"name":"example.org","type":1,"data":"127.0.0.2"}]);
        assert_eq!(dnsbl(&d, "example.org"), Some(true));
        assert_eq!(dnsbl(&d, "other.org"), None);
        d["Answer"][0]["data"] = "127.255.255.254".into();
        assert_eq!(dnsbl(&d, "example.org"), None);
        d["Status"] = 2.into();
        assert_eq!(dnsbl(&d, "example.org"), None);
    }
    #[test]
    fn incomplete_lists_are_not_clear() {
        let mut rows: BTreeMap<_, _> = LISTS.into_iter().map(|zone| (zone, Some(false))).collect();
        assert_eq!(aggregate(rows.clone())["status"], "clear");
        rows.insert(LISTS[1], None);
        assert_eq!(aggregate(rows.clone())["status"], "unknown");
        rows.insert(LISTS[2], Some(true));
        let result = aggregate(rows);
        assert_eq!(result["status"], "listed");
        assert_eq!(result["checked"], 7);
        assert_eq!(result["hits"], 1);
    }
}
