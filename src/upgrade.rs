//! Administrator-initiated updates for nodes with the local updater enabled.

use std::collections::{BTreeSet, HashMap};
use std::sync::MutexGuard;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api::{answer, Admin};
use crate::desktop_agent;
use crate::{App, Shared, AGENT_REPO, AGENT_SIGNING_KEY, MAX_AGENT_BINARY};

const POLL_LIFETIME: Duration = Duration::from_secs(90);
const NODE_DEADLINE: Duration = Duration::from_secs(180);
const LINUX_TARGETS: &[&str] = &["x86_64", "aarch64"];
static STAGING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

fn version(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.split('.');
    let result = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    (parts.next().is_none() && text == format!("{}.{}.{}", result.0, result.1, result.2)).then_some(result)
}

#[derive(Default)]
pub(crate) struct Controller {
    seen: HashMap<i64, Poll>,
    job: Option<Job>,
    last_id: u64,
}

struct Poll {
    version: String,
    desktop: Option<&'static str>,
    at: Instant,
}

struct Job {
    id: u64,
    version: String,
    nodes: Vec<Target>,
    paused: bool,
    offer_deadline: Instant,
    packages: HashMap<&'static str, Bytes>,
}

struct Target {
    id: i64,
    name: String,
    state: Phase,
    desktop: Option<&'static str>,
}

impl Target {
    fn architectures(&self) -> &[&'static str] {
        match &self.desktop {
            Some(target) => std::slice::from_ref(target),
            None => LINUX_TARGETS,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Waiting,
    Active(Instant),
    Complete,
    Failed,
}

impl Phase {
    fn label(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Active(_) => "active",
            Self::Complete => "complete",
            Self::Failed => "failed",
        }
    }
}

impl Job {
    fn expire(&mut self, now: Instant) {
        let offers_expired = !self.paused && now >= self.offer_deadline;
        let mut expired = false;
        for target in &mut self.nodes {
            if (offers_expired && target.state == Phase::Waiting)
                || matches!(target.state, Phase::Active(until) if until <= now)
            {
                target.state = Phase::Failed;
                expired = true;
            }
        }
        if expired {
            self.release_if_done();
        }
    }

    // The panel keeps showing the last job, but after its last possible
    // download there is no reason to retain a binary for every architecture.
    fn release_if_done(&mut self) {
        if !self.running() {
            self.packages.clear();
        }
    }

    fn running(&self) -> bool {
        self.nodes.iter().any(|node| match node.state {
            Phase::Active(_) => true,
            Phase::Waiting => !self.paused,
            Phase::Complete | Phase::Failed => false,
        })
    }

    fn claim(&mut self, node: i64, desktop: Option<&'static str>, now: Instant) -> bool {
        let Some(target) =
            self.nodes.iter_mut().find(|target| target.id == node && target.desktop == desktop)
        else {
            return false;
        };
        match target.state {
            Phase::Waiting if !self.paused && now < self.offer_deadline => {
                target.state = Phase::Active(now + NODE_DEADLINE);
                true
            }
            Phase::Active(_) => true,
            _ => false,
        }
    }

    fn assigned(&self, node: i64) -> Option<&Target> {
        self.nodes.iter().find(|t| t.id == node && matches!(t.state, Phase::Active(_)))
    }

    fn finish(&mut self, node: i64, updated: bool) {
        if let Some(target) =
            self.nodes.iter_mut().find(|t| t.id == node && matches!(t.state, Phase::Active(_)))
        {
            target.state = if updated { Phase::Complete } else { Phase::Failed };
            if updated {
                self.release_if_done();
            } else {
                self.pause();
            }
        }
    }

    fn pause(&mut self) {
        self.paused |= self.nodes.iter().any(|node| node.state == Phase::Waiting);
        self.release_if_done();
    }
}

impl Controller {
    fn tick(&mut self) {
        let now = Instant::now();
        self.seen.retain(|_, poll| now.duration_since(poll.at) < POLL_LIFETIME);
        if let Some(job) = &mut self.job {
            job.expire(now);
        }
    }

    fn targets(&self, app: &App, target: &str) -> anyhow::Result<Vec<Target>> {
        let Some(target) = version(target) else { return Ok(Vec::new()) };
        let nodes = app.db.nodes()?;
        let online = app.agents.read().unwrap_or_else(|error| error.into_inner());
        let mut nodes: Vec<_> = nodes
            .into_iter()
            .filter_map(|node| {
                let poll = self.seen.get(&node.id)?;
                if online.contains_key(&node.id)
                    && version(&poll.version).is_some_and(|current| current < target)
                {
                    Some(Target {
                        id: node.id,
                        name: node.name,
                        state: Phase::Waiting,
                        desktop: poll.desktop,
                    })
                } else {
                    None
                }
            })
            .collect();
        nodes.sort_by_key(|node| node.id);
        Ok(nodes)
    }
}

fn controller(app: &App) -> MutexGuard<'_, Controller> {
    let mut state = crate::db::lock(&app.upgrades);
    state.tick();
    state
}

fn no_store(response: impl IntoResponse) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], response).into_response()
}

fn get_node(app: &App, headers: &HeaderMap) -> Option<i64> {
    let token = crate::agent_ws::bearer(headers)?;
    match tokio::task::block_in_place(|| app.db.node_by_token(token)) {
        Ok(node) => node,
        Err(error) => {
            tracing::warn!("looking up agent update token: {error:#}");
            None
        }
    }
}

fn reports_version(app: &App, node: i64, version: &str) -> bool {
    let reported = app
        .agents
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .get(&node)
        .is_some_and(|agent| agent.metrics.is_some());
    reported
        && tokio::task::block_in_place(|| app.db.node(node))
            .is_ok_and(|node| node.is_some_and(|node| node.agent_version == version))
}

#[derive(Deserialize)]
pub(crate) struct VersionQuery {
    version: String,
}

#[derive(Deserialize)]
pub(crate) struct DesktopPollQuery {
    version: String,
    target: String,
}

#[derive(Deserialize)]
pub(crate) struct Failure {
    id: u64,
}

#[derive(Serialize)]
struct Offer<'a> {
    id: u64,
    version: &'a str,
}

pub(crate) async fn poll(
    State(app): State<Shared>,
    headers: HeaderMap,
    Query(query): Query<VersionQuery>,
) -> Response {
    record_poll(&app, &headers, query.version, None)
}

pub(crate) async fn poll_desktop(
    State(app): State<Shared>,
    headers: HeaderMap,
    Query(query): Query<DesktopPollQuery>,
) -> Response {
    let Some(asset) = desktop_agent::asset(&query.target) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    record_poll(&app, &headers, query.version, Some(asset.target()))
}

fn record_poll(app: &App, headers: &HeaderMap, current: String, desktop: Option<&'static str>) -> Response {
    let Some(node) = get_node(app, headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if version(&current).is_none() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let mut state = controller(app);
    let now = Instant::now();
    state.seen.insert(node, Poll { version: current.clone(), desktop, at: now });
    let offer = state.job.as_mut().and_then(|job| {
        if !job.claim(node, desktop, now) {
            return None;
        }
        if current == job.version {
            if reports_version(app, node, &job.version) {
                job.finish(node, true);
            }
            return None;
        }
        Some(Offer { id: job.id, version: &job.version })
    });
    no_store(Json(json!({ "upgrade": offer })))
}

pub(crate) async fn failed(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(failure): Json<Failure>,
) -> Response {
    let Some(node) = get_node(&app, &headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Some(job) = controller(&app).job.as_mut().filter(|job| job.id == failure.id) {
        job.finish(node, false);
    }
    StatusCode::NO_CONTENT.into_response()
}

pub(crate) async fn download(
    State(app): State<Shared>,
    headers: HeaderMap,
    Path((arch, id)): Path<(String, u64)>,
) -> Response {
    let Some(node) = get_node(&app, &headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let package = controller(&app)
        .job
        .as_ref()
        .filter(|job| job.id == id)
        .and_then(|job| {
            let node = job.assigned(node)?;
            if !node.architectures().contains(&arch.as_str()) {
                return None;
            }
            job.packages.get(arch.as_str())
        })
        .cloned();
    match package {
        Some(package) => no_store(([(header::CONTENT_TYPE, "application/octet-stream")], package)),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn package(app: &App, arch: &str, version: &str) -> Result<Bytes, String> {
    let desktop = desktop_agent::asset(arch);
    let file = match &desktop {
        Some(asset) => asset.filename.to_owned(),
        None => format!("monitor-agent-{arch}-unknown-linux-musl"),
    };
    let url =
        crate::proxied(app, format!("https://github.com/{AGENT_REPO}/releases/download/v{version}/{file}"));
    let sig = format!("{url}.sig");
    let (binary, mut signature) = tokio::try_join!(
        crate::fetch_asset(app, &url, "agent binary", MAX_AGENT_BINARY),
        crate::fetch_asset(app, &sig, "agent signature", 64),
    )?;
    let valid = match desktop {
        Some(asset) => asset.built_for(&binary) && crate::signed(&AGENT_SIGNING_KEY, &binary, &signature),
        None => crate::relayable(&AGENT_SIGNING_KEY, &binary, &signature, arch),
    };
    if !valid {
        return Err(format!("invalid signature or architecture for {arch}"));
    }
    signature.extend(binary);
    Ok(signature.into())
}

pub(crate) async fn status(
    _: Admin,
    State(app): State<Shared>,
    Query(query): Query<VersionQuery>,
) -> Response {
    let state = controller(&app);
    let eligible = match tokio::task::block_in_place(|| state.targets(&app, &query.version)) {
        Ok(nodes) => nodes.len(),
        Err(error) => return crate::api::fail(error),
    };
    let job = state.job.as_ref().map(|job| {
        let nodes: Vec<_> = job
            .nodes
            .iter()
            .map(|node| {
                json!({
                    "id": node.id, "name": node.name, "phase": node.state.label(),
                })
            })
            .collect();
        json!({ "version": job.version, "running": job.running(), "paused": job.paused, "nodes": nodes })
    });
    no_store(Json(json!({ "eligible": eligible, "job": job })))
}

pub(crate) async fn start(_: Admin, State(app): State<Shared>, Json(query): Json<VersionQuery>) -> Response {
    if version(&query.version).is_none() {
        return answer(StatusCode::BAD_REQUEST, "Agent 版本格式有误");
    }
    let Ok(_staging) = STAGING.try_acquire() else {
        return answer(StatusCode::CONFLICT, "正在准备 Agent 安装包");
    };
    let nodes = match checked_targets(&app, &controller(&app), &query.version) {
        Ok(nodes) => nodes,
        Err(response) => return *response,
    };
    if crate::api::latest_tag(&app, AGENT_REPO).await.as_deref() != Some(query.version.as_str()) {
        return answer(StatusCode::CONFLICT, "只能升级到已发布的最新 Agent 版本，请刷新更新页");
    }
    let architectures: BTreeSet<_> =
        nodes.iter().flat_map(|node| node.architectures().iter().copied()).collect();
    let mut fetches = tokio::task::JoinSet::new();
    for arch in architectures {
        let app = app.clone();
        let version = query.version.clone();
        fetches.spawn(async move { package(&app, arch, &version).await.map(|bytes| (arch, bytes)) });
    }
    let mut packages = HashMap::new();
    while let Some(result) = fetches.join_next().await {
        match result.map_err(|error| error.to_string()).and_then(|result| result) {
            Ok((arch, bytes)) => {
                packages.insert(arch, bytes);
            }
            Err(error) => {
                tracing::warn!("staging Agent upgrade {}: {error}", query.version);
                return answer(StatusCode::BAD_GATEWAY, "无法下载或验证这版 Agent 的安装包");
            }
        }
    }

    let mut state = controller(&app);
    let mut nodes = match checked_targets(&app, &state, &query.version) {
        Ok(nodes) => nodes,
        Err(response) => return *response,
    };
    nodes.retain(|node| node.architectures().iter().all(|arch| packages.contains_key(arch)));
    if nodes.is_empty() {
        return answer(StatusCode::CONFLICT, "节点状态有变化，请重新发起升级");
    }
    let id = (chrono::Utc::now().timestamp_millis() as u64).max(state.last_id + 1);
    state.last_id = id;
    state.job = Some(Job {
        id,
        version: query.version,
        nodes,
        paused: false,
        offer_deadline: Instant::now() + NODE_DEADLINE,
        packages,
    });
    StatusCode::NO_CONTENT.into_response()
}

fn checked_targets(app: &App, state: &Controller, target: &str) -> Result<Vec<Target>, Box<Response>> {
    if state.job.as_ref().is_some_and(Job::running) {
        return Err(Box::new(answer(StatusCode::CONFLICT, "已有批次在执行")));
    }
    let nodes = tokio::task::block_in_place(|| state.targets(app, target))
        .map_err(|error| Box::new(crate::api::fail(error)))?;
    if nodes.is_empty() {
        return Err(Box::new(answer(StatusCode::CONFLICT, "没有支持后台升级且在线的待升级节点")));
    }
    Ok(nodes)
}

pub(crate) async fn pause(_: Admin, State(app): State<Shared>) -> Response {
    if let Some(job) = controller(&app).job.as_mut() {
        job.pause();
    }
    StatusCode::NO_CONTENT.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch(now: Instant) -> Job {
        Job {
            id: 1,
            version: "1.3.0".to_owned(),
            nodes: (1..=7)
                .map(|id| Target { id, name: format!("node {id}"), state: Phase::Waiting, desktop: None })
                .collect(),
            paused: false,
            offer_deadline: now + NODE_DEADLINE,
            packages: HashMap::new(),
        }
    }

    #[test]
    fn a_job_releases_packages_only_after_the_last_possible_download() {
        let now = Instant::now();
        for completed in [true, false] {
            let mut job = batch(now);
            job.packages.insert("x86_64", Bytes::from_static(b"package"));
            assert!(job.claim(1, None, now));
            job.pause();
            assert!(!job.packages.is_empty());
            if completed {
                job.finish(1, true);
            } else {
                job.expire(now + NODE_DEADLINE);
            }
            assert!(job.packages.is_empty());
        }
    }

    #[test]
    fn all_nodes_can_claim_the_upgrade_before_any_node_finishes() {
        let now = Instant::now();
        let mut job = batch(now);
        for id in (1..=7).rev() {
            assert!(job.claim(id, None, now));
            assert!(job.assigned(id).is_some());
        }
        assert!(job.running());
        job.finish(7, false);
        assert!(!job.paused && job.running());
    }

    #[test]
    fn a_failure_pauses_unclaimed_nodes_and_allows_active_nodes_to_finish() {
        let now = Instant::now();
        let mut job = batch(now);
        assert!(job.claim(1, None, now));
        assert!(job.claim(2, None, now));
        job.finish(1, false);
        assert!(job.paused && job.running());
        assert!(!job.claim(3, None, now));
        assert!(job.claim(2, None, now));
        job.finish(2, true);
        assert!(job.paused && !job.running());
        job.expire(now + NODE_DEADLINE);
        assert_eq!(job.nodes[2].state, Phase::Waiting);
    }

    #[test]
    fn the_offer_window_and_a_claimed_nodes_timeout_are_independent() {
        let now = Instant::now();
        let poll = now + Duration::from_secs(15);
        let mut job = batch(now);
        assert!(job.claim(1, None, poll));
        job.expire(now + NODE_DEADLINE);
        assert!(job.assigned(1).is_some());
        assert_eq!(job.nodes[1].state, Phase::Failed);
        assert!(job.running());
        assert!(job.claim(1, None, now + NODE_DEADLINE));
        job.expire(poll + NODE_DEADLINE);
        assert_eq!(job.nodes[0].state, Phase::Failed);
        assert!(!job.running());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn polling_grants_only_the_authenticated_nodes_own_package() {
        let app = Shared::new(App::for_test(crate::db::Db::open(":memory:").unwrap()));
        let node = crate::db::Node::default();
        let first = app.db.create_node(&node, "first").unwrap();
        let second = app.db.create_node(&node, "second").unwrap();
        let mut job = batch(Instant::now());
        job.nodes[0].id = first;
        job.nodes[1].id = second;
        job.packages.insert("x86_64", Bytes::from_static(b"linux package"));
        job.packages.insert("aarch64-apple-darwin", Bytes::from_static(b"fixture package"));
        job.nodes[0].desktop = Some("aarch64-apple-darwin");
        controller(&app).job = Some(job);

        let path = || Path(("aarch64-apple-darwin".to_owned(), 1));
        let auth = |token: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::AUTHORIZATION, format!("Bearer {token}").parse().unwrap());
            headers
        };
        let anonymous = download(State(app.clone()), HeaderMap::new(), path()).await;
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
        let linux_path = || Path(("x86_64".to_owned(), 1));
        let waiting = download(State(app.clone()), auth("second"), linux_path()).await;
        assert_eq!(waiting.status(), StatusCode::NOT_FOUND);
        let desktop = poll_desktop(
            State(app.clone()),
            auth("first"),
            Query(DesktopPollQuery { version: "1.2.0".into(), target: "aarch64-apple-darwin".into() }),
        )
        .await;
        let body = axum::body::to_bytes(desktop.into_body(), 1024).await.unwrap();
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&body).unwrap()["upgrade"]["id"], 1);
        let wrong_target = download(State(app.clone()), auth("first"), linux_path()).await;
        assert_eq!(wrong_target.status(), StatusCode::NOT_FOUND);
        let selected = download(State(app.clone()), auth("first"), path()).await;
        assert_eq!(selected.status(), StatusCode::OK);
        assert_eq!(axum::body::to_bytes(selected.into_body(), 1024).await.unwrap(), "fixture package");
        let linux =
            poll(State(app.clone()), auth("second"), Query(VersionQuery { version: "1.2.0".into() })).await;
        let body = axum::body::to_bytes(linux.into_body(), 1024).await.unwrap();
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&body).unwrap()["upgrade"]["id"], 1);
        let old_linux = download(State(app), auth("second"), linux_path()).await;
        assert_eq!(old_linux.status(), StatusCode::OK);
        assert_eq!(axum::body::to_bytes(old_linux.into_body(), 1024).await.unwrap(), "linux package");
    }
}
