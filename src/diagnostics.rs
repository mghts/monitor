//! Network checks are scheduled by the hub and run at the node's exit.
//! Results are scoped to the WebSocket session and configuration revision.
pub mod quality;
mod theme;
pub(crate) use theme::valid_display;
mod web;
pub use web::{admin_detail, detail, overview, run, save, settings};

use crate::{agent_ws, notify, App, Shared};
use anyhow::{ensure, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::time::Duration;
use tokio::sync::mpsc;
use tracing::warn;

pub(crate) const SITES: &[(&str, &str)] = &[
    ("netflix", "Netflix"),
    ("netflix_cdn", "Netflix Preferred CDN"),
    ("disney", "Disney+"),
    ("youtube", "YouTube Premium"),
    ("youtube_cdn", "YouTube CDN"),
    ("prime", "Amazon Prime Video"),
    ("tvb", "TVBAnywhere+"),
    ("iqiyi", "iQiyi Oversea Region"),
    ("bilibili", "Bilibili"),
    ("spotify", "Spotify"),
    ("apple", "Apple Music"),
    ("chatgpt", "ChatGPT"),
    ("gemini", "Gemini"),
    ("claude", "Claude"),
    ("copilot", "Microsoft Copilot"),
    ("tiktok", "TikTok"),
    ("instagram", "Instagram Licensed Audio"),
    ("reddit", "Reddit"),
    ("steam", "Steam"),
    ("google", "Google Search Region"),
    ("bing", "Bing Region"),
    ("wikipedia", "Wikipedia Editability"),
];

#[derive(Clone, Debug, Deserialize, Serialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Policy {
    media: bool,
    quality: bool,
    public_media: bool,
    public_quality: bool,
    public_history: bool,
    notify: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct NewNodes {
    media: bool,
    quality: bool,
}

impl Default for NewNodes {
    fn default() -> Self {
        Self { media: true, quality: true }
    }
}

fn valid_sites(list: &[String]) -> bool {
    list.len() <= SITES.len()
        && list.iter().enumerate().all(|(i, k)| SITES.iter().any(|(id, _)| id == k) && !list[..i].contains(k))
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    revision: u64,
    media_hours: i64,
    quality_hours: i64,
    history_days: i64,
    families: Vec<u8>,
    sites: Vec<String>,
    new_nodes: NewNodes,
    alerts: Vec<String>,
    smtp: bool,
    blacklist: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    extra_sources: bool,
    recheck_ip: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    dns_check: bool,
    timeout: u64,
    retries: u8,
    concurrency: usize,
    nodes: BTreeMap<i64, Policy>,
}
impl Default for Config {
    fn default() -> Self {
        let sites: Vec<_> = SITES.iter().map(|(key, _)| key.to_string()).collect();
        Self {
            revision: 0,
            media_hours: 12,
            quality_hours: 24,
            history_days: 90,
            families: vec![4, 6],
            alerts: sites.iter().filter(|k| !k.ends_with("_cdn")).cloned().collect(),
            sites,
            new_nodes: NewNodes::default(),
            smtp: false,
            blacklist: true,
            extra_sources: false,
            recheck_ip: true,
            dns_check: false,
            timeout: 10,
            retries: 2,
            concurrency: 3,
            nodes: BTreeMap::new(),
        }
    }
}
impl Config {
    fn valid(&self) -> bool {
        (1..=720).contains(&self.media_hours)
            && (1..=720).contains(&self.quality_hours)
            && (1..=365).contains(&self.history_days)
            && (3..=20).contains(&self.timeout)
            && (1..=6).contains(&self.concurrency)
            && self.retries <= 2
            && matches!(self.families.as_slice(), [4] | [6] | [4, 6])
            && valid_sites(&self.sites)
            && valid_sites(&self.alerts)
            && self.nodes.keys().all(|id| *id > 0)
    }
    pub(crate) fn join(&mut self, id: i64) {
        let media = self.new_nodes.media && !self.sites.is_empty();
        let quality = self.new_nodes.quality && (self.blacklist || self.smtp || self.extra_sources);
        if media || quality {
            self.nodes.insert(id, Policy { media, quality, ..Policy::default() });
            self.revision = self.revision.saturating_add(1);
        }
    }
    fn read(app: &App) -> Result<Self> {
        let cfg: Self = match app.db.lookup("diagnostics")? {
            Some(s) => serde_json::from_str(&s)?,
            None => Self::default(),
        };
        ensure!(cfg.valid(), "invalid diagnostics configuration");
        Ok(cfg)
    }
}

#[derive(Default, Debug, Deserialize, Serialize)]
pub struct Snapshot {
    media_at: i64,
    quality_at: i64,
    source: String,
    families: BTreeMap<u8, Family>,
}
#[derive(Default, Debug, Deserialize, Serialize)]
struct Family {
    media: BTreeMap<String, Reading>,
    quality: BTreeMap<String, Reading>,
    ip: Option<IpAddr>,
}
#[derive(Debug, Default, Deserialize, Serialize)]
struct Reading {
    at: i64,
    value: Value,
    error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attempt: Option<Value>,
    // DNS is independent evidence. A missing or rotating CDN address must
    // not turn into an unlock-change event.
    #[serde(default)]
    dns: Option<String>,
    pending: Option<(i64, Value)>,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct Change {
    pub ts: i64,
    family: u8,
    kind: String,
    key: String,
    before: Value,
    after: Value,
}

impl Reading {
    // Preserve the last valid sample on transport errors. An alertable change
    // needs the same evidence again after 60 s, even across a hub restart.
    fn update(&mut self, value: Value, now: i64, confirm: bool) -> Option<Value> {
        self.attempt = None;
        if value["status"] == "unknown" {
            if value.get("providers").is_some() || value.get("sources").is_some() {
                self.attempt = Some(json!({"at":now,"result":value}));
            }
            self.error = Some(value["reason"].as_str().unwrap_or("unknown").into());
            self.pending = None;
            return None;
        }
        self.error = None;
        let changed = !self.value.is_null() && self.value != value;
        if changed && confirm {
            match &self.pending {
                Some((at, v)) if *v == value => {
                    if now - *at < 60 {
                        return None;
                    }
                }
                _ => {
                    self.pending = Some((now, value));
                    return None;
                }
            }
        }
        self.pending = None;
        self.at = now;
        let old = std::mem::replace(&mut self.value, value);
        changed.then_some(old)
    }
}

#[derive(Debug, Serialize)]
struct Job {
    id: u64,
    families: Vec<u8>,
    media: Vec<String>,
    quality: bool,
    smtp: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    smtp_matrix: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    dns_check: bool,
    concurrency: usize,
    timeout: u64,
    retries: u8,
    #[serde(skip)]
    revision: u64,
    #[serde(skip)]
    started: i64,
    #[serde(skip)]
    regular: bool,
    #[serde(skip)]
    source: String,
}
#[derive(Default, Debug)]
pub struct Lane {
    tx: Option<mpsc::Sender<String>>,
    smtp_matrix: bool,
    job: Option<Job>,
    processing: bool,
    manual: bool,
    next: i64,
    revision: u64,
}
pub fn attach(app: &App, id: i64, tag: u64, tx: mpsc::Sender<String>, smtp_matrix: bool) {
    if let Some(agent) =
        app.agents.write().unwrap_or_else(|e| e.into_inner()).get_mut(&id).filter(|a| a.session == tag)
    {
        agent.diagnostics.tx = Some(tx);
        agent.diagnostics.smtp_matrix = smtp_matrix;
    }
}

fn plan(
    cfg: &Config,
    policy: &Policy,
    last: &Snapshot,
    source: String,
    now: i64,
    manual: bool,
) -> Option<Job> {
    let force = manual || (cfg.recheck_ip && source != last.source);
    let regular = policy.media && (force || now - last.media_at >= cfg.media_hours * 3600);
    let media = cfg
        .sites
        .iter()
        .filter(|key| {
            policy.media
                && (regular
                    || cfg.families.iter().any(|f| {
                        last.families
                            .get(f)
                            .and_then(|r| r.media.get(*key))
                            .is_none_or(|r| r.pending.as_ref().is_some_and(|(at, _)| now - *at >= 60))
                    }))
        })
        .cloned()
        .collect::<Vec<_>>();
    let quality = policy.quality
        && (force
            || now - last.quality_at >= cfg.quality_hours * 3600
            || cfg.families.iter().any(|f| {
                last.families.get(f).is_none_or(|r| {
                    r.quality.is_empty()
                        || (cfg.extra_sources && !r.quality.contains_key("ipwho"))
                        || (cfg.smtp && !r.quality.contains_key("smtp"))
                        || (cfg.blacklist && !r.quality.contains_key("blacklist"))
                })
            }));
    if media.is_empty() && !quality {
        return None;
    }
    Some(Job {
        id: rand::random::<u32>().into(),
        families: cfg.families.clone(),
        media,
        quality,
        smtp: quality && cfg.smtp,
        smtp_matrix: false,
        dns_check: cfg.dns_check,
        timeout: cfg.timeout,
        retries: cfg.retries,
        concurrency: cfg.concurrency,
        revision: cfg.revision,
        started: now,
        regular,
        source,
    })
}

fn tick(app: &App, now: i64) -> Result<()> {
    let cfg = Config::read(app)?;
    for (&id, policy) in &cfg.nodes {
        if !policy.media && !policy.quality {
            continue;
        }
        let (manual, tag, smtp_matrix) = {
            let mut agents = app.agents.write().unwrap_or_else(|e| e.into_inner());
            let Some(agent) = agents.get_mut(&id) else { continue };
            let lane = &mut agent.diagnostics;
            if lane.tx.is_none() || lane.processing {
                continue;
            }
            if let Some(job) = &lane.job {
                let budget = (job.media.len().div_ceil(job.concurrency) as u64
                    * (job.timeout + 2)
                    * (1 + job.retries as u64)
                    + 2 * job.timeout)
                    * job.families.len() as u64;
                if now - job.started < (budget + 60) as i64 {
                    continue;
                }
                lane.job = None;
                lane.next = now + 300;
                warn!("node {id}: diagnostic job timed out");
            }
            if lane.revision != cfg.revision {
                lane.revision = cfg.revision;
                lane.next = now + (id.rem_euclid(60) * 7).rem_euclid(60);
            }
            if !lane.manual && lane.next > now {
                continue;
            }
            lane.next = now + 30;
            (lane.manual, agent.session, lane.smtp_matrix)
        };
        let Some(node) = app.db.node(id)? else { continue };
        let source = format!("{}/{}/{}/{}", node.ip, node.ip_other, node.ipv4, node.ipv6);
        let last = app.db.diagnostic(id)?;
        let Some(mut job) = plan(&cfg, policy, &last, source, now, manual) else { continue };
        job.smtp_matrix = job.smtp && smtp_matrix;
        let frame = json!({"method":"diagnostics.run","params":job}).to_string();
        let mut agents = app.agents.write().unwrap_or_else(|e| e.into_inner());
        if let Some(agent) = agents.get_mut(&id).filter(|a| a.session == tag) {
            let lane = &mut agent.diagnostics;
            if lane.tx.as_ref().is_some_and(|tx| tx.try_send(frame).is_ok()) {
                lane.job = Some(job);
                lane.manual = false;
            }
        }
    }
    Ok(())
}

pub async fn schedule(app: Shared) {
    loop {
        if let Err(e) = tokio::task::block_in_place(|| tick(&app, Utc::now().timestamp())) {
            warn!("scheduling diagnostics: {e:#}");
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    family: u8,
    ip: Option<IpAddr>,
    smtp: Option<Value>,
    media: BTreeMap<String, Value>,
}

fn smtp_result(raw: Option<&Value>, matrix: bool) -> Result<Value> {
    let Some(raw) = raw else { return Ok(json!({"status":"unknown","reason":"unknown"})) };
    let valid = |s: &str| matches!(s, "connected" | "unreachable" | "timeout" | "unknown");
    if !matrix {
        let state =
            raw.as_str().filter(|s| valid(s)).ok_or_else(|| anyhow::anyhow!("invalid smtp status"))?;
        return Ok(match state {
            "timeout" | "unknown" => json!({"status":"unknown","reason":state}),
            _ => json!({"status":state}),
        });
    }
    const PROVIDERS: [&str; 5] = ["gmail", "outlook", "yahoo", "qq", "163"];
    ensure!(
        raw.as_object().is_some_and(|o| o.len() == PROVIDERS.len())
            && PROVIDERS.iter().all(|k| raw[k].as_str().is_some_and(valid)),
        "invalid smtp matrix"
    );
    let count = |state: &str| PROVIDERS.iter().filter(|k| raw[**k] == state).count();
    let connected = count("connected");
    let status = if connected > 0 {
        "connected"
    } else if count("unreachable") == PROVIDERS.len() {
        "unreachable"
    } else {
        "unknown"
    };
    let mut result = json!({"status":status,"providers":raw,"connected":connected});
    if status == "unknown" {
        result["reason"] = if count("timeout") > 0 { "timeout" } else { "unknown" }.into();
    }
    Ok(result)
}

pub fn receive(app: &Shared, id: i64, tag: u64, value: Value) {
    let job = {
        let mut agents = app.agents.write().unwrap_or_else(|e| e.into_inner());
        let Some(agent) = agents.get_mut(&id).filter(|a| a.session == tag) else { return };
        let lane = &mut agent.diagnostics;
        if !lane.job.as_ref().is_some_and(|job| value["id"] == job.id) {
            return;
        }
        let Some(job) = lane.job.take() else { return };
        lane.processing = true;
        job
    };
    let app = app.clone();
    tokio::spawn(async move {
        let saved = finish(&app, id, tag, job, value).await;
        let mut agents = app.agents.write().unwrap_or_else(|e| e.into_inner());
        if let Some(agent) = agents.get_mut(&id).filter(|a| a.session == tag) {
            let lane = &mut agent.diagnostics;
            lane.processing = false;
            lane.next = Utc::now().timestamp() + if saved.is_ok() { 60 } else { 300 };
        }
        if let Err(e) = saved {
            warn!("node {id}: diagnostic result rejected: {e:#}")
        }
    });
}

// Rebuild from allowlisted fields. Agent-controlled text, IP addresses, HTML,
// cookies and upstream response bodies never reach summaries or notifications.
fn observation(v: &Value) -> Result<Value> {
    let status = v["status"].as_str().unwrap_or_default();
    if status == "unknown" {
        let reason = v["reason"].as_str().unwrap_or_default();
        ensure!(
            matches!(
                reason,
                "network"
                    | "timeout"
                    | "no_route"
                    | "tls"
                    | "refused"
                    | "rate_limited"
                    | "server"
                    | "redirect"
                    | "denied"
                    | "not_found"
                    | "http"
                    | "challenge"
                    | "too_large"
                    | "no_signal"
                    | "url"
                    | "invalid"
            ),
            "invalid error"
        );
        return Ok(json!({"status":status,"reason":reason}));
    }
    ensure!(
        matches!(status, "available" | "reachable" | "catalog" | "partial" | "restricted" | "observed"),
        "invalid status"
    );
    let mut out = json!({"status":status});
    if let Some(region) = v["region"].as_str() {
        ensure!(region.len() == 2 && region.bytes().all(|b| b.is_ascii_uppercase()), "invalid region");
        out["region"] = region.into();
    }
    if let Some(label) = v["value"].as_str() {
        ensure!(
            !label.is_empty()
                && label.len() <= 48
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)),
            "invalid label"
        );
        out["value"] = label.into();
    }
    if let Some(areas) = v["areas"].as_object() {
        for key in ["CN", "HKMOTW", "TW"] {
            let Some(Value::Bool(allowed)) = areas.get(key) else { anyhow::bail!("invalid area") };
            out["areas"][key] = json!(allowed);
        }
    }
    Ok(out)
}

fn record(
    readings: &mut BTreeMap<String, Reading>,
    change: Change,
    confirm: bool,
    changes: &mut Vec<Change>,
) {
    let reading = readings.entry(change.key.clone()).or_default();
    if let Some(before) = reading.update(change.after.clone(), change.ts, confirm) {
        changes.push(Change { before, ..change });
    }
}
async fn finish(app: &App, id: i64, tag: u64, job: Job, mut value: Value) -> Result<()> {
    let cfg = Config::read(app)?;
    if job.revision != cfg.revision {
        return Ok(());
    }
    let Some(policy) = cfg.nodes.get(&id) else { return Ok(()) };
    let reports: Vec<Report> = serde_json::from_value(value["reports"].take())?;
    ensure!(reports.iter().map(|r| r.family).eq(job.families.iter().copied()), "unexpected families");
    let mut snapshot = app.db.diagnostic(id)?;
    let now = Utc::now().timestamp();
    let mut changes = vec![];
    for r in reports {
        let family = r.family;
        let f = snapshot.families.entry(family).or_default();
        let change = |kind: &str, key: String, after: Value| Change {
            ts: now,
            family,
            kind: kind.into(),
            key,
            before: Value::Null,
            after,
        };
        ensure!(r.media.len() == job.media.len(), "incomplete report");
        for (key, value) in r.media {
            ensure!(job.media.contains(&key), "unexpected service");
            let reading = observation(&value)?;
            let sample = f.media.entry(key.clone()).or_default();
            sample.dns = if job.dns_check && reading["status"] != "unknown" {
                value["dns"]
                    .as_str()
                    .filter(|s| matches!(*s, "consistent" | "local_override"))
                    .map(String::from)
            } else {
                None
            };
            record(&mut f.media, change("media", key, reading), true, &mut changes);
        }
        if job.quality {
            ensure!(
                r.ip.is_none_or(|ip| ip.is_ipv6() == (family == 6) && agent_ws::public(ip)),
                "invalid exit"
            );
            if r.ip.is_some() && f.ip != r.ip {
                // Preserve SMTP history across an address change, but never
                // attribute the previous address's reputation to a new IP.
                f.quality.retain(|k, _| k == "smtp");
            }
            f.ip = r.ip;
            let mut results = quality::lookup(app, &cfg, r.ip).await;
            if job.smtp {
                let observation = smtp_result(r.smtp.as_ref(), job.smtp_matrix)?;
                results.insert("smtp".into(), observation);
            }
            for (key, v) in results {
                record(&mut f.quality, change("quality", key, v), false, &mut changes);
            }
        }
    }
    if job.regular {
        snapshot.media_at = now
    }
    if job.quality {
        snapshot.quality_at = now
    }
    snapshot.source = job.source;
    if !app.agents.read().unwrap_or_else(|e| e.into_inner()).get(&id).is_some_and(|a| a.session == tag) {
        return Ok(());
    }
    if !app.db.save_diagnostic(id, &serde_json::to_string(&cfg)?, &snapshot, &changes)? {
        return Ok(());
    }
    if policy.notify {
        if let Some(node) = app.db.node(id)? {
            if let Some(note) = notification(&cfg, &changes, node.name) {
                notify::send(app, note)
            }
        }
    }
    Ok(())
}
fn notification(cfg: &Config, changes: &[Change], name: String) -> Option<notify::Note> {
    let describe = |v: &Value| {
        let text = match v["status"].as_str() {
            Some("available") => "可用",
            Some("restricted") => "受限",
            Some("partial") => "部分可见",
            Some("reachable") => "网页可达",
            Some("catalog") => "片目可见",
            _ => "观测值",
        };
        let mut s = text.to_string();
        for key in ["region", "value"] {
            if let Some(v) = v[key].as_str() {
                s.push(' ');
                s.push_str(v)
            }
        }
        if let Some(areas) = v["areas"].as_object() {
            for (k, v) in areas {
                s.push_str(&format!(" {k} {}", if v == true { "✓" } else { "×" }))
            }
        }
        s
    };
    let lines = changes
        .iter()
        .filter(|c| c.kind == "media" && cfg.alerts.contains(&c.key))
        .map(|c| {
            let site = SITES.iter().find(|(k, _)| *k == c.key).map_or(c.key.as_str(), |p| p.1);
            format!("IPv{} {site} · {} → {}", c.family, describe(&c.before), describe(&c.after))
        })
        .collect::<Vec<_>>();
    (!lines.is_empty()).then(|| notify::Note {
        event: "unlock_change",
        node: name.clone(),
        title: "流媒体解锁状态变化".into(),
        message: format!("{name}\n{}", lines.join("\n")),
        ..Default::default()
    })
}
pub fn prune(app: &App) -> Result<()> {
    let cfg = Config::read(app)?;
    app.db.prune_diagnostics(Utc::now().timestamp() - cfg.history_days * 86400)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, Node};
    use axum::{
        extract::{Path, State},
        http::HeaderMap,
        response::Response,
    };
    use std::sync::Arc;

    async fn body(res: Response) -> Value {
        assert_eq!(res.status(), 200);
        let bytes = axum::body::to_bytes(res.into_body(), 65536).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }
    fn setup() -> (Shared, i64, Config) {
        let app = Arc::new(App::for_test(Db::open(":memory:").unwrap()));
        let id = app
            .db
            .create_node(&Node { name: "test".into(), public: true, ..Default::default() }, "token")
            .unwrap();
        let mut cfg = Config {
            revision: 1,
            families: vec![4],
            sites: vec!["youtube".into(), "netflix".into()],
            ..Config::default()
        };
        cfg.nodes.insert(id, Policy { media: true, public_media: true, notify: true, ..Default::default() });
        app.db.set("diagnostics", &serde_json::to_string(&cfg).unwrap()).unwrap();
        app.db.set("theme_config:default", r#"{"networkChecks":{"home":["youtube"]}}"#).unwrap();
        (app, id, cfg)
    }
    #[test]
    fn smtp_matrix_validates_and_retains_partial_results() {
        let mut raw = json!({"gmail":"timeout","outlook":"unknown","yahoo":"timeout","qq":"connected","163":"unreachable"});
        assert_eq!(smtp_result(Some(&raw), true).unwrap()["connected"], 1);
        assert!(smtp_result(Some(&raw), false).is_err());
        assert_eq!(smtp_result(Some(&json!("connected")), false).unwrap()["status"], "connected");
        raw["qq"] = "timeout".into();
        let mut sample = Reading::default();
        sample.update(smtp_result(Some(&raw), true).unwrap(), 1, false);
        assert_eq!(sample.attempt.unwrap()["result"]["providers"], raw);
        raw["qq"] = "invalid".into();
        assert!(smtp_result(Some(&raw), true).is_err());
        raw["other"] = "connected".into();
        assert!(smtp_result(Some(&raw), true).is_err());
    }

    #[test]
    fn new_nodes_inherit_checks_only_on_creation_and_never_inherit_public_access() {
        let app = App::for_test(Db::open(":memory:").unwrap());
        let node = Node { public: true, ..Default::default() };
        let first = app.db.create_node(&node, "one").unwrap();
        let mut cfg = Config::read(&app).unwrap();
        let policy = &cfg.nodes[&first];
        assert!(policy.media && policy.quality);
        assert!(!policy.notify && !policy.public_media && !policy.public_quality && !policy.public_history);
        cfg.nodes.get_mut(&first).unwrap().media = false;
        cfg.new_nodes.quality = false;
        app.db.set("diagnostics", &serde_json::to_string(&cfg).unwrap()).unwrap();

        let until = Utc::now().timestamp() + crate::api::REGISTER_WINDOW;
        app.db.set("register_until", &until.to_string()).unwrap();
        app.db.set("register_key", "test").unwrap();
        assert_eq!(
            app.db.register_node(&node, "two", "test", until).unwrap(),
            crate::db::Registration::Created
        );
        let second = app.db.node_by_token("two").unwrap().unwrap();
        let mut next = Config::read(&app).unwrap();
        assert!(next.revision > cfg.revision);
        assert!(!next.nodes[&first].media && next.nodes[&first].quality);
        assert!(next.nodes[&second].media && !next.nodes[&second].quality);
        next.new_nodes.media = false;
        app.db.set("diagnostics", &serde_json::to_string(&next).unwrap()).unwrap();
        let third = app.db.create_node(&node, "three").unwrap();
        assert!(!Config::read(&app).unwrap().nodes.contains_key(&third));
    }

    #[test]
    fn theme_preferences_only_accept_known_platforms_and_presentation_fields() {
        assert!(valid_display(&json!({"home":["youtube"],"details":null})));
        for invalid in [
            json!({"home":["youtube","youtube"]}),
            json!({"details":["unknown"]}),
            json!({"display":"wrong"}),
            json!({"public_quality":true}),
        ] {
            assert!(!valid_display(&invalid));
        }
    }

    #[test]
    fn invalid_input_and_secret_fields_are_not_forwarded() {
        assert!(!Config { concurrency: 0, ..Default::default() }.valid());
        assert!(!Config { families: vec![4, 4], ..Default::default() }.valid());
        assert!(!Config { sites: vec!["http://private".into()], ..Default::default() }.valid());
        assert!(observation(&json!({"status":"observed","value":"203.0.113.9"})).is_err());
        assert_eq!(
            observation(&json!({"status":"reachable","ip":"203.0.113.9"})).unwrap(),
            json!({"status":"reachable"})
        );
    }
    #[tokio::test]
    async fn additional_quality_sources_are_opt_in_and_hidden_when_disabled() {
        let (app, id, mut cfg) = setup();
        assert!(!cfg.extra_sources);
        let missing = quality::lookup(&app, &cfg, None).await;
        assert_eq!(missing.keys().collect::<Vec<_>>(), ["blacklist"]);
        let policy = cfg.nodes.get_mut(&id).unwrap();
        policy.quality = true;
        policy.public_quality = true;
        let stored = serde_json::to_string(&cfg).unwrap();
        app.db.set("diagnostics", &stored).unwrap();
        let mut snapshot = Snapshot::default();
        let family = snapshot.families.entry(4).or_default();
        for k in ["blacklist", "ipwho", "ipapi", "abuseipdb"] {
            family.quality.entry(k.into()).or_default().update(json!({"status":"observed"}), 1, false);
        }
        app.db.save_diagnostic(id, &stored, &snapshot, &[]).unwrap();
        let data = body(detail(State(app.clone()), HeaderMap::new(), Path(id)).await).await;
        let fields = data["families"]["4"]["quality"].as_object().unwrap();
        assert_eq!(fields.keys().collect::<Vec<_>>(), ["blacklist"]);
        cfg.extra_sources = true;
        let enabled = quality::lookup(&app, &cfg, None).await;
        assert!(enabled.contains_key("ipwho") && enabled.contains_key("ipapi"));
    }
    #[test]
    fn timers_and_confirmation() {
        let (_, id, cfg) = setup();
        let mut snapshot = Snapshot::default();
        let policy = &cfg.nodes[&id];
        let now = 100000;
        let plan_at = |s: &Snapshot, t| plan(&cfg, policy, s, String::new(), t, false);
        let first = plan_at(&snapshot, now).unwrap();
        assert!(!first.quality);
        assert_eq!(first.media, cfg.sites);
        snapshot.media_at = now;
        let family = snapshot.families.entry(4).or_default();
        for k in &cfg.sites {
            family.media.entry(k.clone()).or_default().update(json!({"status":"available"}), now, true);
        }
        assert!(plan_at(&snapshot, now + 1).is_none());
        let changed = json!({"status":"restricted"});
        let get = |s: &mut Snapshot| {
            s.families.get_mut(&4).unwrap().media.get_mut("youtube").unwrap().update(
                changed.clone(),
                now + 1,
                true,
            )
        };
        assert_eq!(get(&mut snapshot), None);
        assert!(plan_at(&snapshot, now + 60).is_none());
        let retry = plan_at(&snapshot, now + 61).unwrap();
        assert_eq!(retry.media, ["youtube"]);
        assert!(!retry.regular);
        let sample = snapshot.families.get_mut(&4).unwrap().media.get_mut("youtube").unwrap();
        assert_eq!(sample.update(changed.clone(), now + 61, true).unwrap()["status"], "available");
        assert_eq!(sample.update(json!({"status":"unknown","reason":"timeout"}), now + 66, true), None);
        assert_eq!(sample.value, changed);
        assert_eq!(sample.at, now + 61);
        assert!(plan_at(&snapshot, now + 43200).is_some());
    }
    #[tokio::test]
    async fn changes_are_confirmed_persisted_and_queued_once() {
        let (mut app, id, mut cfg) = setup();
        cfg.dns_check = true;
        let stored = serde_json::to_string(&cfg).unwrap();
        app.db.set("diagnostics", &stored).unwrap();
        let (tx, mut notes) = mpsc::channel(4);
        Arc::get_mut(&mut app).unwrap().notes = tx;
        let (wire, _rx) = mpsc::channel(1);
        app.agents.write().unwrap().insert(id, agent_ws::Agent::new(12, wire));
        let job = || plan(&cfg, &cfg.nodes[&id], &Snapshot::default(), "test".into(), 100_000, true).unwrap();
        let payload = |status: &str, dns: &str| {
            json!({"reports":[{"family":4,"media":{
                "netflix":{"status":status,"dns":dns},
                "youtube":{"status":status,"dns":dns}
            }}]})
        };
        finish(&app, id, 12, job(), payload("available", "consistent")).await.unwrap();
        finish(&app, id, 12, job(), payload("available", "local_override")).await.unwrap();
        finish(&app, id, 12, job(), payload("restricted", "consistent")).await.unwrap();
        let errors = json!({"reports":[{"family":4,"media":{
            "netflix":{"status":"unknown","reason":"timeout"},
            "youtube":{"status":"unknown","reason":"tls"}
        }}]});
        finish(&app, id, 12, job(), errors).await.unwrap();
        let snapshot = app.db.diagnostic(id).unwrap();
        let previous = &snapshot.families[&4].media["netflix"];
        assert_eq!(previous.value["status"], "available");
        assert_eq!(previous.error.as_deref(), Some("timeout"));
        assert!(previous.pending.is_none());
        finish(&app, id, 12, job(), payload("restricted", "consistent")).await.unwrap();
        assert!(notes.try_recv().is_err());
        assert!(app.db.diagnostic_changes(id, 0).unwrap().is_empty());

        // Advance just the persisted confirmation timestamps. The production
        // finish path still validates the session, config and entire response.
        let mut snapshot = app.db.diagnostic(id).unwrap();
        for r in snapshot.families.get_mut(&4).unwrap().media.values_mut() {
            r.pending.as_mut().unwrap().0 -= 61;
        }
        assert!(app.db.save_diagnostic(id, &stored, &snapshot, &[]).unwrap());
        finish(&app, id, 11, job(), payload("restricted", "consistent")).await.unwrap();
        assert!(notes.try_recv().is_err());
        finish(&app, id, 12, job(), payload("restricted", "consistent")).await.unwrap();
        let note = notes.try_recv().unwrap();
        assert_eq!(note.event, "unlock_change");
        assert!(note.message.contains("Netflix") && note.message.contains("YouTube Premium"));
        finish(&app, id, 12, job(), payload("restricted", "consistent")).await.unwrap();
        assert!(notes.try_recv().is_err());
        assert_eq!(app.db.diagnostic_changes(id, 0).unwrap().len(), 2);
    }

    #[tokio::test]
    async fn smtp_details_require_capability_and_quality_visibility() {
        for capable in [false, true] {
            let (app, id, mut cfg) = setup();
            cfg.smtp = true;
            cfg.blacklist = false;
            cfg.nodes.insert(id, Policy { quality: true, public_quality: true, ..Default::default() });
            app.db.set("diagnostics", &serde_json::to_string(&cfg).unwrap()).unwrap();
            let (tx, _rx) = mpsc::channel(1);
            app.agents.write().unwrap().insert(id, agent_ws::Agent::new(12, tx));
            let (sender, mut receiver) = mpsc::channel(1);
            attach(&app, id, 12, sender, capable);
            tick(&app, 100000).unwrap();
            tick(&app, 100065).unwrap();
            let frame: Value = serde_json::from_str(&receiver.try_recv().unwrap()).unwrap();
            assert_eq!(frame["params"].get("smtp_matrix"), capable.then_some(&Value::Bool(true)));
            let job = app.agents.write().unwrap().get_mut(&id).unwrap().diagnostics.job.take().unwrap();
            let smtp = if capable {
                json!({"gmail":"timeout","outlook":"unknown","yahoo":"timeout","qq":"connected","163":"unreachable"})
            } else {
                json!("connected")
            };
            finish(&app, id, 12, job, json!({"reports":[{"family":4,"media":{},"smtp":smtp}]}))
                .await
                .unwrap();
            let read = || detail(State(app.clone()), HeaderMap::new(), Path(id));
            let report = body(read().await).await;
            let result = &report["families"]["4"]["quality"]["smtp"]["result"];
            assert_eq!(result["status"], "connected");
            assert_eq!(result.get("providers").is_some(), capable);
            cfg.nodes.get_mut(&id).unwrap().public_quality = false;
            app.db.set("diagnostics", &serde_json::to_string(&cfg).unwrap()).unwrap();
            assert_eq!(read().await.status(), 404);
        }
    }

    #[tokio::test]
    async fn dispatch_persist_and_redact() {
        let (app, id, mut cfg) = setup();
        let tag = 12;
        let (tx, _rx) = mpsc::channel(1);
        app.agents.write().unwrap().insert(id, agent_ws::Agent::new(tag, tx));
        let (sender, mut rx) = mpsc::channel(1);
        tick(&app, 100000).unwrap();
        assert!(rx.try_recv().is_err());
        attach(&app, id, tag, sender, false);
        tick(&app, 100001).unwrap();
        tick(&app, 100065).unwrap();
        let frame: Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
        assert_eq!(frame["method"], "diagnostics.run");
        assert!(frame["params"].get("source").is_none());
        let job = app.agents.write().unwrap().get_mut(&id).unwrap().diagnostics.job.take().unwrap();
        let payload = json!({"reports":[{"family":4,"media":{"youtube":{"status":"available","region":"JP"},"netflix":{"status":"partial"}}}]});
        finish(&app, id, tag, job, payload).await.unwrap();
        let summary = body(overview(State(app.clone()), HeaderMap::new()).await).await;
        let row = &summary["nodes"][id.to_string()]["families"]["4"];
        assert_eq!(row["media"]["youtube"]["result"]["region"], "JP");
        assert!(row["media"].get("netflix").is_none());
        let mut snapshot = app.db.diagnostic(id).unwrap();
        snapshot.families.get_mut(&4).unwrap().ip = Some("203.0.113.9".parse().unwrap());
        let change = Change {
            ts: Utc::now().timestamp(),
            family: 4,
            kind: "media".into(),
            key: "netflix".into(),
            before: json!({"status":"available"}),
            after: json!({"status":"partial"}),
        };
        let changes = [change];
        assert!(notification(&cfg, &changes, "test".into()).unwrap().message.contains("Netflix"));
        app.db.save_diagnostic(id, &serde_json::to_string(&cfg).unwrap(), &snapshot, &changes).unwrap();
        let read = || detail(State(app.clone()), HeaderMap::new(), Path(id));
        let d = body(read().await).await;
        assert!(d.get("changes").is_none());
        assert!(!d.to_string().contains("203.0.113"));
        cfg.nodes.get_mut(&id).unwrap().public_history = true;
        app.db.set("diagnostics", &serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(body(read().await).await["changes"][0]["key"], "netflix");
        app.db
            .set("theme_config:default", r#"{"networkChecks":{"details":["youtube"],"show_time":false}}"#)
            .unwrap();
        let limited = body(read().await).await;
        assert_eq!(limited["changes"], json!([]));
        assert_eq!(limited["show_time"], false);
        assert!(limited["families"]["4"]["media"].get("netflix").is_none());
        let full = body(admin_detail(crate::api::Admin, State(app.clone()), Path(id)).await).await;
        assert_eq!(full["changes"][0]["key"], "netflix");
        assert_eq!(full["families"]["4"]["media"]["netflix"]["result"]["status"], "partial");
        app.db
            .set("theme_config:default", r#"{"networkChecks":{"home":["youtube"],"media":false}}"#)
            .unwrap();
        assert_eq!(read().await.status(), 404);
        assert_eq!(
            body(overview(State(app.clone()), HeaderMap::new()).await).await["home"],
            json!(["youtube"])
        );
        app.db.set("theme_config:default", r#"{"networkChecks":{"home":["youtube"]}}"#).unwrap();
        cfg.nodes.get_mut(&id).unwrap().public_media = false;
        app.db.set("diagnostics", &serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(read().await.status(), 404);
        assert_eq!(body(overview(State(app.clone()), HeaderMap::new()).await).await["nodes"], json!({}));
        app.db.set("public_page", "off").unwrap();
        assert_eq!(read().await.status(), 401);
    }
}
