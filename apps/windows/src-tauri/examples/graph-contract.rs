//! Explicit UI contract/scale adapter. Never the production launcher or Root.
//! No model, capture, credentials, database or actual work data is connected.
#[cfg(windows)]
mod fixture {
    use memoweave_desktop::*;
    use memoweave_domain::*;
    use memoweave_memory_graph::*;
    use serde::Deserialize;
    use std::{path::PathBuf, sync::Arc};

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Control {
        mode: String,
        revision: u64,
    }
    struct Core {
        control: PathBuf,
    }
    fn event() -> EntityId {
        serde_json::from_value(serde_json::json!("31111111-1111-4111-8111-111111111111")).unwrap()
    }
    fn stamp(revision: u64) -> Epochs {
        Epochs {
            policy: revision,
            deletion: 1,
        }
    }
    fn unavailable() -> UiError {
        error(
            "ui_graph_contract_unavailable",
            "明确编写的图谱契约失败：当前没有可读取的数据。",
        )
    }
    fn graph(revision: u64, center: Option<EntityId>, empty: bool) -> GraphSlice {
        let nodes = if empty {
            vec![]
        } else {
            (0..300)
                .map(|i| GraphNode {
                    id: if i == 0 {
                        format!("event:{}", event())
                    } else {
                        format!("ui-scale:{i:03}")
                    },
                    kind: if i == 0 {
                        NodeKind::Event
                    } else {
                        [
                            NodeKind::Person,
                            NodeKind::Project,
                            NodeKind::Fact,
                            NodeKind::Document,
                            NodeKind::Audio,
                            NodeKind::Image,
                            NodeKind::Source,
                            NodeKind::Observation,
                            NodeKind::Transcript,
                            NodeKind::Task,
                        ][(i - 1) % 10]
                    },
                    label: format!("明确编写的界面节点 {i:03}"),
                    entity: (i == 0).then(event),
                    source: None,
                    revision: None,
                    time_label: Some("界面规模控制 · 非工作事实".into()),
                    availability: "unconfirmed".into(),
                })
                .collect::<Vec<_>>()
        };
        let mut edges = vec![];
        if !empty {
            for i in 1..300 {
                edges.push(EvidenceEdge {
                    from: nodes[0].id.clone(),
                    to: nodes[i].id.clone(),
                    relation: Relation::Evidence,
                    evidence_key: format!("authored-ui-star:{i}"),
                    status: "explicit_ui_contract".into(),
                });
            }
            for i in 0..300 {
                edges.push(EvidenceEdge {
                    from: nodes[i].id.clone(),
                    to: nodes[(i + 1) % 300].id.clone(),
                    relation: Relation::Evidence,
                    evidence_key: format!("authored-ui-ring:{i}"),
                    status: "explicit_ui_contract".into(),
                });
            }
            edges.push(EvidenceEdge {
                from: nodes[1].id.clone(),
                to: nodes[5].id.clone(),
                relation: Relation::Evidence,
                evidence_key: "authored-ui-extra".into(),
                status: "explicit_ui_contract".into(),
            });
        }
        let graph = GraphSlice {
            epochs: stamp(revision),
            center: (!empty && center.is_some()).then(|| format!("event:{}", event())),
            nodes,
            edges,
            truncated: false,
            next: None,
            gaps: vec![],
            anchors: vec![],
        };
        graph.validate().unwrap();
        graph
    }
    impl Core {
        fn control(&self) -> Result<Control, UiError> {
            let bytes = std::fs::read(&self.control).map_err(|_| unavailable())?;
            if bytes.len() > 1024 {
                return Err(unavailable());
            }
            let control: Control = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
            if !["full", "empty", "error", "withdrawn"].contains(&control.mode.as_str())
                || control.revision == 0
            {
                return Err(unavailable());
            }
            Ok(control)
        }
    }
    impl DesktopCore for Core {
        fn handle(&self, request: &IpcRequest) -> Result<DesktopView, UiError> {
            let state = self.control()?;
            match &request.action {
                DesktopAction::GetStatus {} => Ok(DesktopView::Status {
                    status: DesktopStatus {
                        mode: AdapterMode::UiContract,
                        today: chrono::Local::now().date_naive().to_string(),
                        timezone: "Asia/Shanghai".into(),
                        core_ready: true,
                        memory_ready: state.mode != "withdrawn",
                        global_stopped: false,
                        chat_ready: false,
                        detail:
                            "独立原生UI契约 · 300个明确编写节点；未连接真实工作资料、感知或模型"
                                .into(),
                        sources: vec![],
                        initial_event: None,
                    },
                }),
                DesktopAction::GetMemorySettings {} => Ok(DesktopView::MemorySettings {
                    settings: MemorySettings {
                        enabled: state.mode != "withdrawn",
                        policy_revision: state.revision,
                        cleanup_pending: false,
                        work_days: 180,
                    },
                }),
                DesktopAction::GetNotifications {} => Ok(DesktopView::Notifications {
                    snapshot: memoweave_notifications::Snapshot {
                        revision: 0,
                        unread: 0,
                        omitted: 0,
                        items: vec![],
                    },
                }),
                DesktopAction::GetMemoryGraph {
                    event: selected, ..
                } => {
                    if matches!(state.mode.as_str(), "error" | "withdrawn")
                        || selected.is_some_and(|e| e != event())
                    {
                        return Err(unavailable());
                    }
                    Ok(DesktopView::MemoryGraph {
                        graph: graph(state.revision, *selected, state.mode == "empty"),
                    })
                }
                DesktopAction::GetMemoryNeighborhood {
                    event: selected,
                    node,
                    hops,
                    ..
                } => {
                    if state.mode != "full" || selected.is_some_and(|e| e != event()) {
                        return Err(unavailable());
                    }
                    let source = graph(state.revision, *selected, false);
                    let projected = project_neighborhood(
                        source.epochs,
                        source.nodes,
                        source.edges,
                        Some(node),
                        300,
                        *hops,
                        |_| true,
                        || {
                            self.control()
                                .ok()
                                .filter(|s| s.mode == "full")
                                .map(|s| stamp(s.revision))
                        },
                    )
                    .map_err(|_| unavailable())?;
                    Ok(DesktopView::MemoryGraph { graph: projected })
                }
                DesktopAction::ReadGraphNode {
                    event: selected,
                    node,
                    ..
                } => {
                    if state.mode != "full" || selected.is_some_and(|e| e != event()) {
                        return Err(unavailable());
                    }
                    let node = graph(state.revision, *selected, false)
                        .nodes
                        .into_iter()
                        .find(|n| &n.id == node)
                        .ok_or_else(unavailable)?;
                    Ok(DesktopView::GraphNodeDetail {
                        detail: Box::new(GraphNodeDetail {
                            node,
                            version: format!("explicit-ui-contract:{}", state.revision),
                            fact: None,
                            sources: vec![],
                            sources_truncated: false,
                        }),
                    })
                }
                DesktopAction::TimelinePage { date, .. } => Ok(DesktopView::Timeline {
                    date: date.clone(),
                    items: vec![],
                    next_cursor: None,
                    snapshot_id: None,
                    snapshot_watermark: 0,
                    coverage: "明确编写的UI规模契约；不是业务时间线".into(),
                }),
                _ => Err(error("ui_contract_only", "独立图谱UI契约未连接此功能。")),
            }
        }
    }
    pub fn run() {
        let control = std::env::args_os()
            .nth(1)
            .map(PathBuf::from)
            .expect("explicit graph UI control JSON required");
        let core = Arc::new(Core { control });
        core.control().expect("valid explicit UI control");
        memoweave_desktop::run(core);
    }
}
#[cfg(windows)]
fn main() {
    fixture::run()
}
#[cfg(not(windows))]
fn main() {}
