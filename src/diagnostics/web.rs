use super::theme::Display;
use super::*;
use crate::api::{answer, fail, Admin};
use crate::auth::authed;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;

fn respond(f: impl FnOnce() -> Result<Response>) -> Response {
    f().unwrap_or_else(fail)
}
fn invalid(text: &str) -> Response {
    answer(StatusCode::BAD_REQUEST, text)
}

pub async fn settings(_: Admin, State(app): State<Shared>) -> Response {
    respond(|| {
        let config = Config::read(&app)?;
        let keys = quality::KEYS
            .iter()
            .map(|k| (*k, app.db.get(&format!("diagnostic_{k}")).is_some_and(|s| !s.is_empty())))
            .collect::<BTreeMap<_, _>>();
        Ok(Json(json!({"config":config,"sites":SITES,"keys":keys})).into_response())
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    config: Config,
    #[serde(default)]
    keys: BTreeMap<String, String>,
}

pub async fn save(_: Admin, State(app): State<Shared>, Json(update): Json<Update>) -> Response {
    respond(|| {
        let mut cfg = update.config;
        if !cfg.valid() {
            return Ok(invalid("请检查周期、保留天数、协议和检测项目"));
        }
        if !cfg.blacklist && !cfg.smtp && !cfg.extra_sources && cfg.nodes.values().any(|p| p.quality) {
            return Ok(invalid("已启用 IP 质量，请至少选择一个检测项目"));
        }
        let mut keys = vec![];
        for (k, v) in update.keys {
            if !quality::KEYS.contains(&k.as_str())
                || v.len() > 256
                || !v.bytes().all(|b| b.is_ascii_graphic())
            {
                return Ok(invalid("数据源或密钥格式不正确"));
            }
            keys.push((format!("diagnostic_{k}"), v));
        }
        let raw = app.db.lookup("diagnostics")?;
        let current = raw.as_deref().map(serde_json::from_str::<Config>).transpose()?.unwrap_or_default();
        let conflict = || answer(StatusCode::CONFLICT, "设置已变更，请刷新后重试");
        if current.revision != cfg.revision {
            return Ok(conflict());
        }
        let nodes = app.db.nodes()?;
        cfg.nodes.retain(|id, _| nodes.iter().any(|n| n.id == *id));
        cfg.revision = current.revision.saturating_add(1);
        if !app.db.save_diagnostic_config(raw.as_deref(), &serde_json::to_string(&cfg)?, &keys)? {
            return Ok(conflict());
        }
        Ok(Json(json!({"config":cfg})).into_response())
    })
}

#[derive(Deserialize)]
pub struct Run {
    ids: Vec<i64>,
}

pub async fn run(_: Admin, State(app): State<Shared>, Json(req): Json<Run>) -> Response {
    respond(|| {
        let cfg = Config::read(&app)?;
        let mut queued = vec![];
        let mut agents = app.agents.write().unwrap_or_else(|e| e.into_inner());
        for id in req.ids {
            if !cfg.nodes.get(&id).is_some_and(|p| p.quality || (p.media && !cfg.sites.is_empty())) {
                continue;
            }
            if let Some(agent) = agents.get_mut(&id) {
                let lane = &mut agent.diagnostics;
                if lane.tx.is_some() && !lane.manual && lane.job.is_none() && !lane.processing {
                    lane.manual = true;
                    queued.push(id)
                }
            }
        }
        if queued.is_empty() {
            return Ok(invalid("没有可检测的节点，请检查已保存的开关、Agent 版本、在线状态或正在执行的任务"));
        }
        Ok(Json(json!({"queued":queued})).into_response())
    })
}

struct Access<'a> {
    cfg: &'a Config,
    policy: &'a Policy,
    admin: bool,
    display: &'a Display,
}
impl Access<'_> {
    fn media(&self) -> bool {
        self.policy.media
            && (self.admin || self.policy.public_media)
            && self.display.media
            && self
                .display
                .details
                .as_ref()
                .is_none_or(|keys| keys.iter().any(|k| self.cfg.sites.contains(k)))
    }
    fn quality(&self) -> bool {
        self.policy.quality && (self.admin || self.policy.public_quality) && self.display.quality
    }
    fn allowed(&self, kind: &str, key: &str) -> bool {
        match kind {
            "media" => {
                self.media()
                    && self.cfg.sites.iter().any(|s| s == key)
                    && self.display.details.as_ref().is_none_or(|keys| keys.iter().any(|s| s == key))
            }
            "quality" => {
                self.quality()
                    && match key {
                        "smtp" => self.cfg.smtp,
                        "blacklist" => self.cfg.blacklist,
                        "ipwho" | "ipapi" | "abuseipdb" => self.cfg.extra_sources,
                        _ => false,
                    }
            }
            _ => false,
        }
    }
    fn history(&self) -> bool {
        self.display.history && (self.admin || self.policy.public_history)
    }
    fn view(&self, snapshot: &Snapshot, summary: bool) -> Value {
        let mut out = json!({"families":{}});
        if self.media() {
            out["media_at"] = snapshot.media_at.into();
        }
        if !summary && self.quality() {
            out["quality_at"] = snapshot.quality_at.into();
        }
        for (&family, f) in &snapshot.families {
            if !self.cfg.families.contains(&family) {
                continue;
            }
            let mut row = json!({});
            if !summary && self.quality() && self.admin {
                row["ip"] = json!(f.ip)
            }
            for (kind, readings) in [("media", &f.media), ("quality", &f.quality)] {
                for (key, sample) in readings {
                    if !self.allowed(kind, key) || (summary && !self.admin && kind != "media") {
                        continue;
                    }
                    row[kind][key] = json!({"at":sample.at,"result":sample.value,"error":sample.error,"confirming":sample.pending.is_some()});
                    if let Some(attempt) = &sample.attempt {
                        row[kind][key]["attempt"] = attempt.clone();
                    }
                    if self.cfg.dns_check
                        && self.display.show_dns
                        && kind == "media"
                        && sample.pending.is_none()
                        && sample.error.is_none()
                    {
                        row[kind][key]["dns"] = json!(sample.dns);
                    }
                }
            }
            if row != json!({}) {
                out["families"][family.to_string()] = row;
            }
        }
        out
    }
}

pub async fn overview(State(app): State<Shared>, headers: HeaderMap) -> Response {
    respond(|| {
        let admin = authed(&app, &headers);
        if !admin && !app.public_page() {
            return Ok(answer(StatusCode::UNAUTHORIZED, "需要登录后查看"));
        }
        let cfg = Config::read(&app)?;
        let mut rows = json!({});
        let theme = Display::read(&app)?;
        let home: Vec<_> = theme.home.into_iter().filter(|key| cfg.sites.contains(key)).collect();
        // The admin overview doubles as the management dashboard. Visitors
        // get only the selected home platforms, independent of detail tabs.
        let summary = Display { details: (!admin).then(|| home.clone()), ..Display::default() };
        let states = if admin {
            app.agents
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .map(|(id, a)| {
                    let l = &a.diagnostics;
                    (
                        *id,
                        if l.tx.is_none() {
                            "legacy"
                        } else if l.processing || l.job.is_some() {
                            "running"
                        } else if l.manual {
                            "queued"
                        } else {
                            "ready"
                        },
                    )
                })
                .collect()
        } else {
            BTreeMap::new()
        };
        if admin || !home.is_empty() {
            for node in app.db.nodes()? {
                if !admin && !node.public {
                    continue;
                }
                let default = Policy::default();
                let access = Access {
                    display: &summary,
                    cfg: &cfg,
                    policy: cfg.nodes.get(&node.id).unwrap_or(&default),
                    admin,
                };
                if !admin && !access.media() {
                    continue;
                }
                let mut row = access.view(&app.db.diagnostic(node.id)?, true);
                if admin {
                    row["state"] = states.get(&node.id).copied().unwrap_or("offline").into();
                }
                rows[node.id.to_string()] = row;
            }
        }
        Ok(Json(json!({"nodes":rows,"home":home,"display":theme.display,"show_region":theme.show_region}))
            .into_response())
    })
}

pub async fn detail(State(app): State<Shared>, headers: HeaderMap, Path(id): Path<i64>) -> Response {
    respond(|| {
        let admin = authed(&app, &headers);
        if !admin && (!app.public_page() || !app.db.node_public(id)) {
            return Ok(answer(StatusCode::UNAUTHORIZED, "需要登录后查看"));
        }
        report(&app, id, admin, &Display::read(&app)?)
    })
}

pub async fn admin_detail(_: Admin, State(app): State<Shared>, Path(id): Path<i64>) -> Response {
    respond(|| report(&app, id, true, &Display::default()))
}

fn report(app: &App, id: i64, admin: bool, display: &Display) -> Result<Response> {
    let cfg = Config::read(app)?;
    let policy = cfg.nodes.get(&id).cloned().unwrap_or_default();
    let access = Access { cfg: &cfg, policy: &policy, admin, display };
    if !access.media() && !access.quality() {
        return Ok(answer(StatusCode::NOT_FOUND, "暂无公开检测结果"));
    }
    let mut out = access.view(&app.db.diagnostic(id)?, false);
    out["show_time"] = display.show_time.into();
    out["show_dns"] = display.show_dns.into();
    out["enabled"] = json!({"media":access.media(),"quality":access.quality(),"history":access.history()});
    if access.history() {
        let mut changes = app.db.diagnostic_changes(id, Utc::now().timestamp() - cfg.history_days * 86400)?;
        changes.retain(|c| cfg.families.contains(&c.family) && access.allowed(&c.kind, &c.key));
        out["changes"] = json!(changes);
    }
    Ok(Json(out).into_response())
}
