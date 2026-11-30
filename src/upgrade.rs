//! Administrator-initiated rolling updates for nodes with the local updater enabled.

use std::collections::HashMap;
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
use crate::{App, Shared, AGENT_REPO, AGENT_SIGNING_KEY, MAX_AGENT_BINARY};

const POLL_LIFETIME: Duration = Duration::from_secs(90);
const NODE_DEADLINE: Duration = Duration::from_secs(180);
const BATCH_SIZE: usize = 4;

fn version(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.split('.');
    let result = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    (parts.next().is_none() && text == format!("{}.{}.{}", result.0, result.1, result.2)).then_some(result)
}

#[derive(Default)]
pub(crate) struct Controller {
    seen: HashMap<i64, (String, Instant)>,
    job: Option<Job>,
    last_id: u64,
}

struct Job {
    id: u64,
    version: String,
    nodes: Vec<Target>,
    paused: bool,
    packages: [Bytes; 2],
}

struct Target {
    id: i64,
    name: String,
    state: Phase,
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
    fn reserve(&mut self, now: Instant) {
        for target in &mut self.nodes {
            if matches!(target.state, Phase::Active(until) if until <= now) {
                target.state = Phase::Failed;
                self.paused = true;
            }
        }
        if self.paused || self.in_flight() {
            return;
        }
        let limit = if self.nodes.iter().any(|node| node.state == Phase::Complete) { BATCH_SIZE } else { 1 };
        for target in self.nodes.iter_mut().filter(|node| node.state == Phase::Waiting).take(limit) {
            target.state = Phase::Active(now + NODE_DEADLINE);
        }
    }

    fn in_flight(&self) -> bool {
        self.nodes.iter().any(|node| matches!(node.state, Phase::Active(_)))
    }

    fn running(&self) -> bool {
        self.in_flight() || (!self.paused && self.nodes.iter().any(|node| node.state == Phase::Waiting))
    }

    fn assigned(&self, node: i64) -> bool {
        self.nodes.iter().any(|t| t.id == node && matches!(t.state, Phase::Active(_)))
    }

    fn finish(&mut self, node: i64, updated: bool) {
        if let Some(target) =
            self.nodes.iter_mut().find(|t| t.id == node && matches!(t.state, Phase::Active(_)))
        {
            target.state = if updated { Phase::Complete } else { Phase::Failed };
            self.paused |= !updated;
        }
    }
}

impl Controller {
    fn tick(&mut self) {
        let now = Instant::now();
        self.seen.retain(|_, (_, at)| now.duration_since(*at) < POLL_LIFETIME);
        if let Some(job) = &mut self.job {
            job.reserve(now);
        }
    }

    fn targets(&self, app: &App, target: &str) -> anyhow::Result<Vec<Target>> {
        let Some(target) = version(target) else { return Ok(Vec::new()) };
        let online = app.agents.read().unwrap_or_else(|error| error.into_inner());
        let mut nodes: Vec<_> = app
            .db
            .nodes()?
            .into_iter()
            .filter_map(|node| {
                let (current, _) = self.seen.get(&node.id)?;
                if online.contains_key(&node.id) && version(current).is_some_and(|current| current < target) {
                    Some(Target { id: node.id, name: node.name, state: Phase::Waiting })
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
    let mut state = app.upgrades.lock().unwrap_or_else(|error| error.into_inner());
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
    let Some(node) = get_node(&app, &headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if version(&query.version).is_none() {
        return StatusCode::BAD_REQUEST.into_response();
    }

    let mut state = controller(&app);
    state.seen.insert(node, (query.version.clone(), Instant::now()));
    let offer = state.job.as_mut().and_then(|job| {
        if job.assigned(node) && query.version == job.version && reports_version(&app, node, &job.version) {
            job.finish(node, true);
            job.reserve(Instant::now());
        }
        job.assigned(node).then_some(Offer { id: job.id, version: &job.version })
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
    let index = match arch.as_str() {
        "x86_64" => 0,
        "aarch64" => 1,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let package = controller(&app)
        .job
        .as_ref()
        .filter(|job| job.id == id && job.assigned(node))
        .map(|job| job.packages[index].clone());
    match package {
        Some(package) => no_store(([(header::CONTENT_TYPE, "application/octet-stream")], package)),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn package(app: &App, arch: &str, version: &str) -> Result<Bytes, String> {
    let url = crate::proxied(
        app,
        format!(
        "https://github.com/{AGENT_REPO}/releases/download/v{version}/monitor-agent-{arch}-unknown-linux-musl"
    ),
    );
    let sig = format!("{url}.sig");
    let (binary, mut signature) = tokio::try_join!(
        crate::fetch_asset(app, &url, "agent binary", MAX_AGENT_BINARY),
        crate::fetch_asset(app, &sig, "agent signature", 64),
    )?;
    if !crate::relayable(&AGENT_SIGNING_KEY, &binary, &signature, arch) {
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
    if let Err(response) = ready_targets(&app, &query.version) {
        return *response;
    }
    if crate::api::latest_tag(&app, AGENT_REPO).await.as_deref() != Some(query.version.as_str()) {
        return answer(StatusCode::CONFLICT, "只能升级到已发布的最新 Agent 版本，请刷新更新页");
    }
    let packages = match tokio::try_join!(
        package(&app, "x86_64", &query.version),
        package(&app, "aarch64", &query.version)
    ) {
        Ok((x86, arm)) => [x86, arm],
        Err(error) => {
            tracing::warn!("staging Agent upgrade {}: {error}", query.version);
            return answer(StatusCode::BAD_GATEWAY, "无法下载或验证这版 Agent 的安装包");
        }
    };

    let mut state = controller(&app);
    let nodes = match checked_targets(&app, &state, &query.version) {
        Ok(nodes) => nodes,
        Err(response) => return *response,
    };
    let id = (chrono::Utc::now().timestamp_millis() as u64).max(state.last_id + 1);
    state.last_id = id;
    let mut job = Job { id, version: query.version, nodes, paused: false, packages };
    job.reserve(Instant::now());
    state.job = Some(job);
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

fn ready_targets(app: &App, target: &str) -> Result<(), Box<Response>> {
    checked_targets(app, &controller(app), target).map(|_| ())
}

pub(crate) async fn pause(_: Admin, State(app): State<Shared>) -> Response {
    if let Some(job) = controller(&app).job.as_mut() {
        job.paused = true;
    }
    StatusCode::NO_CONTENT.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch() -> Job {
        Job {
            id: 1,
            version: "1.3.0".to_owned(),
            nodes: (1..=7)
                .map(|id| Target { id, name: format!("node {id}"), state: Phase::Waiting })
                .collect(),
            paused: false,
            packages: [Bytes::new(), Bytes::new()],
        }
    }

    #[test]
    fn a_successful_canary_releases_one_batch_and_a_failure_holds_the_remainder() {
        let now = Instant::now();
        let mut job = batch();
        job.reserve(now);
        assert!(job.assigned(1));
        assert!(!job.assigned(2));
        job.finish(1, true);
        job.reserve(now);
        for id in 2..=5 {
            assert!(job.assigned(id));
        }
        job.finish(2, false);
        for id in 3..=5 {
            job.finish(id, true);
        }
        job.reserve(now);
        assert!(job.paused && !job.running());
        assert!(!job.assigned(6));
    }

    #[test]
    fn a_missing_canary_times_out_without_releasing_the_remainder() {
        let now = Instant::now();
        let mut job = batch();
        job.reserve(now);
        job.reserve(now + NODE_DEADLINE);
        assert!(!job.assigned(2));
        assert_eq!(job.nodes[0].state, Phase::Failed);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn packages_are_only_available_to_the_authenticated_node_in_the_current_batch() {
        let app = Shared::new(App::for_test(crate::db::Db::open(":memory:").unwrap()));
        let node = crate::db::Node::default();
        let first = app.db.create_node(&node, "first").unwrap();
        let second = app.db.create_node(&node, "second").unwrap();
        let mut job = batch();
        job.nodes[0].id = first;
        job.nodes[1].id = second;
        job.packages[0] = Bytes::from_static(b"fixture package");
        controller(&app).job = Some(job);

        let path = || Path(("x86_64".to_owned(), 1));
        let auth = |token: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::AUTHORIZATION, format!("Bearer {token}").parse().unwrap());
            headers
        };
        let anonymous = download(State(app.clone()), HeaderMap::new(), path()).await;
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
        let waiting = download(State(app.clone()), auth("second"), path()).await;
        assert_eq!(waiting.status(), StatusCode::NOT_FOUND);
        let selected = download(State(app), auth("first"), path()).await;
        assert_eq!(selected.status(), StatusCode::OK);
        assert_eq!(axum::body::to_bytes(selected.into_body(), 1024).await.unwrap(), "fixture package");
    }
}
