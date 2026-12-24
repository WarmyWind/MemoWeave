//! SQLite persistence helpers (`KBG/3`) for speaker clusters, segment claims, and hotword suggestions.
use crate::kb_store::{KbStore, now_ms};
use memoweave_desktop::{HotwordSuggestion, UiError, error};
use memoweave_domain::RunId;
use memoweave_storage::rusqlite;
use serde::{Deserialize, Serialize};

fn err() -> UiError {
    error("kb_storage_error", "知识库感知数据存储失败，请稍后重试。")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct StoredSpeakerCluster {
    pub cluster_id: String,
    pub session_key: String,
    pub ordinal: u32,
    pub label: String,
    pub dims: u32,
    pub centroid: Vec<f32>,
    pub sample_count: u32,
    pub claimed_person_id: Option<String>,
    pub claimed_person_name: Option<String>,
    pub created_ms: i64,
    pub updated_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct StoredSpeakerSegment {
    pub source_id: String,
    pub unit_index: u32,
    pub speaker_cluster_id: String,
    pub cluster_label: String,
    pub track_role: Option<String>,
    pub meeting_app: Option<String>,
    pub updated_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct StoredSpeakerClaim {
    pub claim_key: String,
    pub source_id: String,
    pub unit_index: Option<u32>,
    pub speaker_cluster_id: Option<String>,
    pub person_name: String,
    pub person_id: String,
    pub enrolled_voiceprint: bool,
    pub updated_ms: i64,
}

pub(crate) fn encode_f32_vec(v: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 4);
    for &x in v {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

pub(crate) fn decode_f32_vec(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

impl KbStore {
    pub(crate) fn list_speaker_clusters_for_session(
        &self,
        session_key: &str,
        dims: u32,
    ) -> Result<Vec<StoredSpeakerCluster>, UiError> {
        self.storage_reader()
            .query(|db| {
                db.query_map(
                    "SELECT cluster_id,session_key,ordinal,label,dims,centroid,sample_count,claimed_person_id,claimed_person_name,created_ms,updated_ms
                     FROM kbg_speaker_clusters WHERE session_key=?1 AND dims=?2 ORDER BY ordinal ASC",
                    rusqlite::params![session_key, dims as i64],
                    |r| {
                        let blob: Vec<u8> = r.get(5)?;
                        Ok(StoredSpeakerCluster {
                            cluster_id: r.get(0)?,
                            session_key: r.get(1)?,
                            ordinal: r.get::<_, i64>(2)?.max(0) as u32,
                            label: r.get(3)?,
                            dims: r.get::<_, i64>(4)?.max(0) as u32,
                            centroid: decode_f32_vec(&blob),
                            sample_count: r.get::<_, i64>(6)?.max(0) as u32,
                            claimed_person_id: r.get(7)?,
                            claimed_person_name: r.get(8)?,
                            created_ms: r.get(9)?,
                            updated_ms: r.get(10)?,
                        })
                    },
                )
            })
            .map_err(|_| err())
    }

    pub(crate) fn upsert_speaker_cluster(&self, c: &StoredSpeakerCluster) -> Result<(), UiError> {
        let blob = encode_f32_vec(&c.centroid);
        self.commit_kbg("upsert_speaker_cluster", &(&c.cluster_id, c.sample_count, c.updated_ms), |tx| {
            tx.execute(
                "INSERT INTO kbg_speaker_clusters(cluster_id,session_key,ordinal,label,dims,centroid,sample_count,claimed_person_id,claimed_person_name,created_ms,updated_ms)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
                 ON CONFLICT(cluster_id) DO UPDATE SET centroid=excluded.centroid,sample_count=excluded.sample_count,
                 claimed_person_id=COALESCE(excluded.claimed_person_id,kbg_speaker_clusters.claimed_person_id),
                 claimed_person_name=COALESCE(excluded.claimed_person_name,kbg_speaker_clusters.claimed_person_name),
                 updated_ms=excluded.updated_ms",
                rusqlite::params![
                    c.cluster_id, c.session_key, c.ordinal as i64, c.label, c.dims as i64, blob,
                    c.sample_count as i64, c.claimed_person_id, c.claimed_person_name, c.created_ms, c.updated_ms
                ],
            )?;
            Ok(serde_json::json!({"cluster_id": c.cluster_id}))
        })?;
        Ok(())
    }

    pub(crate) fn upsert_speaker_segment(&self, s: &StoredSpeakerSegment) -> Result<(), UiError> {
        self.commit_kbg("upsert_speaker_segment", &(&s.source_id, s.unit_index, &s.speaker_cluster_id), |tx| {
            tx.execute(
                "INSERT INTO kbg_speaker_segments(source_id,unit_index,speaker_cluster_id,cluster_label,track_role,meeting_app,updated_ms)
                 VALUES(?1,?2,?3,?4,?5,?6,?7)
                 ON CONFLICT(source_id,unit_index) DO UPDATE SET speaker_cluster_id=excluded.speaker_cluster_id,
                 cluster_label=excluded.cluster_label,track_role=COALESCE(excluded.track_role,kbg_speaker_segments.track_role),
                 meeting_app=COALESCE(excluded.meeting_app,kbg_speaker_segments.meeting_app),updated_ms=excluded.updated_ms",
                rusqlite::params![s.source_id, s.unit_index as i64, s.speaker_cluster_id, s.cluster_label, s.track_role, s.meeting_app, s.updated_ms],
            )?;
            Ok(serde_json::json!({"source_id": s.source_id, "unit_index": s.unit_index}))
        })?;
        Ok(())
    }

    pub(crate) fn list_speaker_segments_for_source(
        &self,
        source_id: &str,
    ) -> Result<Vec<StoredSpeakerSegment>, UiError> {
        self.storage_reader()
            .query(|db| {
                db.query_map(
                    "SELECT source_id,unit_index,speaker_cluster_id,cluster_label,track_role,meeting_app,updated_ms
                     FROM kbg_speaker_segments WHERE source_id=?1 ORDER BY unit_index ASC",
                    rusqlite::params![source_id],
                    |r| {
                        Ok(StoredSpeakerSegment {
                            source_id: r.get(0)?,
                            unit_index: r.get::<_, i64>(1)?.max(0) as u32,
                            speaker_cluster_id: r.get(2)?,
                            cluster_label: r.get(3)?,
                            track_role: r.get(4)?,
                            meeting_app: r.get(5)?,
                            updated_ms: r.get(6)?,
                        })
                    },
                )
            })
            .map_err(|_| err())
    }

    pub(crate) fn count_speaker_segments_for_cluster(&self, cluster_id: &str) -> Result<u32, UiError> {
        self.storage_reader()
            .query(|db| {
                db.query_row(
                    "SELECT COUNT(*) FROM kbg_speaker_segments WHERE speaker_cluster_id=?1",
                    rusqlite::params![cluster_id],
                    |r| Ok(r.get::<_, i64>(0)?.max(0) as u32),
                )
            })
            .map_err(|_| err())
    }

    pub(crate) fn upsert_speaker_claim(&self, claim: &StoredSpeakerClaim) -> Result<(), UiError> {
        self.commit_kbg("upsert_speaker_claim", claim, |tx| {
            tx.execute(
                "INSERT INTO kbg_speaker_claims(claim_key,source_id,unit_index,speaker_cluster_id,person_name,person_id,enrolled_voiceprint,updated_ms)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
                 ON CONFLICT(claim_key) DO UPDATE SET person_name=excluded.person_name,person_id=excluded.person_id,
                 enrolled_voiceprint=MAX(kbg_speaker_claims.enrolled_voiceprint,excluded.enrolled_voiceprint),
                 updated_ms=excluded.updated_ms",
                rusqlite::params![
                    claim.claim_key,
                    claim.source_id,
                    claim.unit_index.map(i64::from),
                    claim.speaker_cluster_id,
                    claim.person_name,
                    claim.person_id,
                    i32::from(claim.enrolled_voiceprint),
                    claim.updated_ms
                ],
            )?;
            if let Some(cid) = &claim.speaker_cluster_id {
                tx.execute(
                    "UPDATE kbg_speaker_clusters SET claimed_person_id=?2, claimed_person_name=?3, updated_ms=?4 WHERE cluster_id=?1",
                    rusqlite::params![cid, claim.person_id, claim.person_name, claim.updated_ms],
                )?;
            }
            Ok(serde_json::json!({"claim_key": claim.claim_key}))
        })?;
        Ok(())
    }

    pub(crate) fn list_speaker_claims_for_source(
        &self,
        source_id: &str,
    ) -> Result<Vec<StoredSpeakerClaim>, UiError> {
        self.storage_reader()
            .query(|db| {
                db.query_map(
                    "SELECT claim_key,source_id,unit_index,speaker_cluster_id,person_name,person_id,enrolled_voiceprint,updated_ms
                     FROM kbg_speaker_claims WHERE source_id=?1 ORDER BY updated_ms DESC, rowid DESC",
                    rusqlite::params![source_id],
                    |r| {
                        Ok(StoredSpeakerClaim {
                            claim_key: r.get(0)?,
                            source_id: r.get(1)?,
                            unit_index: r.get::<_, Option<i64>>(2)?.map(|v| v.max(0) as u32),
                            speaker_cluster_id: r.get(3)?,
                            person_name: r.get(4)?,
                            person_id: r.get(5)?,
                            enrolled_voiceprint: r.get::<_, i32>(6)? != 0,
                            updated_ms: r.get(7)?,
                        })
                    },
                )
            })
            .map_err(|_| err())
    }

    pub(crate) fn find_speaker_claim_for_cluster(
        &self,
        cluster_id: &str,
    ) -> Result<Option<StoredSpeakerClaim>, UiError> {
        self.storage_reader()
            .query(|db| {
                Ok(db
                    .query_row(
                        "SELECT claim_key,source_id,unit_index,speaker_cluster_id,person_name,person_id,enrolled_voiceprint,updated_ms
                         FROM kbg_speaker_claims WHERE speaker_cluster_id=?1 ORDER BY updated_ms DESC LIMIT 1",
                        rusqlite::params![cluster_id],
                        |r| {
                            Ok(StoredSpeakerClaim {
                                claim_key: r.get(0)?,
                                source_id: r.get(1)?,
                                unit_index: r.get::<_, Option<i64>>(2)?.map(|v| v.max(0) as u32),
                                speaker_cluster_id: r.get(3)?,
                                person_name: r.get(4)?,
                                person_id: r.get(5)?,
                                enrolled_voiceprint: r.get::<_, i32>(6)? != 0,
                                updated_ms: r.get(7)?,
                            })
                        },
                    )
                    .ok())
            })
            .map_err(|_| err())
    }

    pub(crate) fn enqueue_hotword_suggestions(
        &self,
        items: &[crate::hotword_corrector::HotwordSuggestionCandidate],
        source_title: Option<&str>,
    ) -> Result<usize, UiError> {
        if items.is_empty() {
            return Ok(0);
        }
        let ts = now_ms();
        let src = source_title
            .map(|s| s.trim().chars().take(120).collect::<String>())
            .filter(|s| !s.is_empty());
        let capped: Vec<_> = items.iter().take(3).cloned().collect();
        let val = self.commit_kbg("enqueue_hotword_suggestions", &(&capped, &src, ts), |tx| {
            let mut added = 0usize;
            for cand in &capped {
                let pending: i64 = tx
                    .query_row(
                        "SELECT COUNT(*) FROM kbg_hotword_suggestions WHERE status='pending'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                if pending >= 32 {
                    break;
                }
                let fp = cand.entry.trim().to_lowercase();
                let id = format!("hws-{}", RunId::new());
                let changed = tx.execute(
                    "INSERT OR IGNORE INTO kbg_hotword_suggestions(id,entry,term,wrong_form,reason,source_title,status,fingerprint,created_ms,updated_ms)
                     VALUES(?1,?2,?3,?4,?5,?6,'pending',?7,?8,?8)",
                    rusqlite::params![id, cand.entry, cand.term, cand.wrong_form, cand.reason, src, fp, ts],
                )?;
                added += changed;
            }
            Ok(serde_json::json!({"added": added}))
        })?;
        Ok(val["added"].as_u64().unwrap_or(0) as usize)
    }

    pub(crate) fn list_pending_hotword_suggestions(&self) -> Result<Vec<HotwordSuggestion>, UiError> {
        self.storage_reader()
            .query(|db| {
                db.query_map(
                    "SELECT id,entry,term,wrong_form,reason,source_title,status,created_ms
                     FROM kbg_hotword_suggestions WHERE status='pending' ORDER BY created_ms DESC LIMIT 32",
                    [],
                    |r| {
                        Ok(HotwordSuggestion {
                            id: r.get(0)?,
                            entry: r.get(1)?,
                            term: r.get(2)?,
                            wrong_form: r.get(3)?,
                            reason: r.get(4)?,
                            source_title: r.get(5)?,
                            status: r.get(6)?,
                            created_at_ms: r.get(7)?,
                        })
                    },
                )
            })
            .map_err(|_| err())
    }

    pub(crate) fn get_hotword_suggestion(&self, id: &str) -> Result<Option<HotwordSuggestion>, UiError> {
        self.storage_reader()
            .query(|db| {
                Ok(db
                    .query_row(
                        "SELECT id,entry,term,wrong_form,reason,source_title,status,created_ms
                         FROM kbg_hotword_suggestions WHERE id=?1",
                        rusqlite::params![id],
                        |r| {
                            Ok(HotwordSuggestion {
                                id: r.get(0)?,
                                entry: r.get(1)?,
                                term: r.get(2)?,
                                wrong_form: r.get(3)?,
                                reason: r.get(4)?,
                                source_title: r.get(5)?,
                                status: r.get(6)?,
                                created_at_ms: r.get(7)?,
                            })
                        },
                    )
                    .ok())
            })
            .map_err(|_| err())
    }

    pub(crate) fn set_hotword_suggestion_status(&self, id: &str, status: &str) -> Result<(), UiError> {
        let ts = now_ms();
        self.commit_kbg("set_hotword_suggestion_status", &(id, status, ts), |tx| {
            tx.execute(
                "UPDATE kbg_hotword_suggestions SET status=?2, updated_ms=?3 WHERE id=?1",
                rusqlite::params![id, status, ts],
            )?;
            Ok(serde_json::json!({"id": id, "status": status}))
        })?;
        Ok(())
    }
}
