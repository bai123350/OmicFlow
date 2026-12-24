//! Study-bound independent reviews and an explicit fourth cross-check.
//! The IPC accepts a claim and local locators, never precomputed findings.
use super::*;
use crate::{
    models::{self, ModelSelection},
    network, project_permissions, token_usage,
};
mod agents;
mod material;
#[cfg(test)]
mod tests;
use agents::Review;
use material::{Library, Packet, Target};

const STALE: &str = "课题、稿件、证据、审查记录或模型已变化，请刷新后重新确认。";
const DAMAGED: &str = "审查记录已损坏或含凭据。";

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    Read {
        before: Option<i64>,
        study: Option<i64>,
    },
    Run {
        study: i64,
        revision: String,
        target: Target,
        mode: Mode,
        confirmed: bool,
    },
    Resolve {
        study: i64,
        revision: String,
        report: i64,
        decision: Decision,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    Rules,
    Model,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Accept,
    Decline,
    Defer,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Decision {
    role: usize,
    outcome: Outcome,
    note: String,
}

#[derive(Serialize, Deserialize)]
struct Report {
    packet: Packet,
    model: Option<String>,
    review: Review,
}

fn valid(text: &str, max: usize) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= max
        && !text.contains('\0')
        && !models::contains_provider_key(text)
}

fn hash(value: impl Serialize) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&value).expect("panel fields"))
    )
}

struct Desk<'a> {
    project: &'a str,
    study: i64,
    library: Library,
    revision: String,
    head: i64,
    model: Option<&'a ModelSelection>,
}

impl<'a> Desk<'a> {
    fn load(
        c: &Connection,
        project: &'a str,
        session: i64,
        model: Option<&'a ModelSelection>,
    ) -> Result<Option<Self>, String> {
        report_exports::active_session(c, Some(session))?;
        let Some(study) = selected(c, project, session, false)? else {
            return Ok(None);
        };
        c.execute_batch("CREATE TABLE IF NOT EXISTS desktop_panel_log(
            project TEXT NOT NULL, study INTEGER NOT NULL, seq INTEGER NOT NULL,
            parent INTEGER, body TEXT NOT NULL, digest TEXT NOT NULL, created TEXT NOT NULL,
            PRIMARY KEY(project,study,seq),
            FOREIGN KEY(project,study) REFERENCES desktop_studies(project,id) ON DELETE CASCADE);
            CREATE INDEX IF NOT EXISTS desktop_panel_children ON desktop_panel_log(study,parent,seq);").map_err(db)?;
        let head = c
            .query_row(
                "SELECT coalesce(max(seq),0) FROM desktop_panel_log WHERE project=?1 AND study=?2",
                params![project, study],
                |r| r.get::<_, i64>(0),
            )
            .map_err(db)?;
        let library = material::library(c, project, study)?;
        let revision = hash((project, session, study, &library, model, head));
        Ok(Some(Self {
            project,
            study,
            library,
            revision,
            head,
            model,
        }))
    }

    fn guard(&self, study: i64, revision: &str) -> Result<(), String> {
        if self.study != study || self.revision != revision {
            Err(STALE.into())
        } else {
            Ok(())
        }
    }

    fn append(
        &self,
        c: &Connection,
        parent: Option<i64>,
        body: &impl Serialize,
    ) -> Result<i64, String> {
        let body = serde_json::to_string(body).map_err(|_| DAMAGED)?;
        if secret(
            &serde_json::from_str(&body).map_err(|_| DAMAGED)?,
            &CredentialSnapshot::read(),
        ) {
            return Err(DAMAGED.into());
        }
        let seq = self.head + 1;
        let created = chrono::Utc::now().to_rfc3339();
        let digest = hash((self.project, self.study, seq, parent, &created, &body));
        c.execute(
            "INSERT INTO desktop_panel_log(project,study,seq,parent,body,digest,created)
            VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![self.project, self.study, seq, parent, body, digest, created],
        )
        .map_err(db)?;
        Ok(seq)
    }

    fn records<T: serde::de::DeserializeOwned>(
        &self,
        c: &Connection,
        parent: Option<i64>,
        before: i64,
        limit: i64,
    ) -> Result<Vec<(i64, String, T)>, String> {
        let mut q = c
            .prepare(
                "SELECT seq,created,body,digest FROM desktop_panel_log
            WHERE project=?1 AND study=?2 AND parent IS ?3 AND seq<?4 ORDER BY seq DESC LIMIT ?5",
            )
            .map_err(db)?;
        let mut rows = q
            .query(params![self.project, self.study, parent, before, limit])
            .map_err(db)?;
        let keys = CredentialSnapshot::read();
        let mut result = vec![];
        while let Some(r) = rows.next().map_err(db)? {
            let seq: i64 = r.get(0).map_err(db)?;
            let date: String = r.get(1).map_err(db)?;
            let body: String = r.get(2).map_err(db)?;
            let digest: String = r.get(3).map_err(db)?;
            if digest != hash((self.project, self.study, seq, parent, &date, &body)) {
                return Err(DAMAGED.into());
            }
            let value: Value = serde_json::from_str(&body).map_err(|_| DAMAGED)?;
            if secret(&value, &keys) {
                return Err(DAMAGED.into());
            }
            result.push((
                seq,
                date,
                serde_json::from_value(value).map_err(|_| DAMAGED)?,
            ));
        }
        Ok(result)
    }

    fn resolve(&self, c: &Connection, report: i64, decision: Decision) -> Result<(), String> {
        let report_row = self
            .records::<Report>(c, None, report.saturating_add(1), 1)?
            .pop();
        let Some((id, _, data)) = report_row else {
            return Err(STALE.into());
        };
        if id != report || !self.library.current(&data.packet) {
            return Err(STALE.into());
        }
        if decision.role >= 4 || !valid(&decision.note, 800) {
            return Err("请选取审查意见并填写 1 至 800 字的理由。".into());
        }
        let n: i64 = c
            .query_row(
                "SELECT count(*) FROM desktop_panel_log WHERE study=?1 AND parent=?2",
                params![self.study, report],
                |r| r.get(0),
            )
            .map_err(db)?;
        if n >= 100 {
            return Err("本报告已保存 100 条处理记录。".into());
        }
        self.append(c, Some(report), &decision)?;
        Ok(())
    }

    fn view(&self, c: &Connection, before: Option<i64>) -> Result<Value, String> {
        let mut reports = self.records::<Report>(c, None, before.unwrap_or(i64::MAX), 11)?;
        let more = reports.len() > 10;
        reports.truncate(10);
        let mut history = vec![];
        for (id, created, data) in reports {
            let decisions = self.records::<Decision>(c, Some(id), i64::MAX, 100)?;
            let stale = !self.library.current(&data.packet);
            history.push(
                json!({"id":id,"created":created,"data":data,"stale":stale,"decisions":decisions}),
            );
        }
        let result = json!({"study":self.study,"library":self.library,"history":history,"more":more,
            "revision":self.revision,"model":self.model});
        if secret(&result, &CredentialSnapshot::read()) {
            return Err(DAMAGED.into());
        }
        Ok(result)
    }
}

async fn model_for_review(store: &ChatStore, session: i64) -> Option<ModelSelection> {
    let model = store.model_for_session(Some(session), None).await.ok()?;
    (model != ModelSelection::local() && !secret(&json!(model), &CredentialSnapshot::read()))
        .then_some(model)
}

async fn run_panel(
    store: &ChatStore,
    project: &str,
    session: i64,
    request: Request,
) -> Result<Value, String> {
    let proj = project.to_owned();
    let model = model_for_review(store, session).await;
    let chosen = model.clone();
    // End the database transaction before network I/O. No model can write a
    // decision or choose a different archive version on the researcher's behalf.
    let (study, revision, packet, mode, confirmed) = match request {
        Request::Run {
            study,
            revision,
            target,
            mode,
            confirmed,
        } => {
            let expected = revision.clone();
            let packet = store
                .run(move |mut conn| {
                    let tx = conn
                        .transaction_with_behavior(TransactionBehavior::Immediate)
                        .map_err(db)?;
                    let desk = Desk::load(&tx, &proj, session, chosen.as_ref())?.ok_or(STALE)?;
                    desk.guard(study, &expected)?;
                    let packet = desk.library.packet(target)?;
                    tx.commit().map_err(db)?;
                    Ok(packet)
                })
                .await?;
            (study, revision, packet, mode, confirmed)
        }
        other => {
            return store
                .run(move |mut conn| {
                    let tx = conn
                        .transaction_with_behavior(TransactionBehavior::Immediate)
                        .map_err(db)?;
                    let load = || Desk::load(&tx, &proj, session, chosen.as_ref());
                    let Some(desk) = load()? else {
                        if matches!(
                            other,
                            Request::Read {
                                before: None,
                                study: None
                            }
                        ) {
                            return Ok(json!({"study":null}));
                        }
                        return Err(STALE.into());
                    };
                    let value = match other {
                        Request::Read { before, study } => {
                            if study.is_some_and(|s| s != desk.study)
                                || before.is_some() && study.is_none()
                            {
                                return Err(STALE.into());
                            }
                            desk.view(&tx, before)?
                        }
                        Request::Resolve {
                            study,
                            revision,
                            report,
                            decision,
                        } => {
                            desk.guard(study, &revision)?;
                            desk.resolve(&tx, report, decision)?;
                            load()?.ok_or(STALE)?.view(&tx, Some(report + 1))?
                        }
                        _ => unreachable!(),
                    };
                    tx.commit().map_err(db)?;
                    Ok(value)
                })
                .await
        }
    };

    let key = format!("panel:{revision}");
    let _lease = store.start_review(&key)?;
    let (review, used) = match mode {
        Mode::Rules => (agents::local(&packet), None),
        Mode::Model => {
            let scope = Some(project);
            let settings = store.agent_settings(scope).await?.0;
            agents::authorize(
                &packet,
                model.as_ref(),
                confirmed,
                settings.max_iterations,
                settings.max_context_sources.unwrap_or(10),
            )?;
            let selected = model.as_ref().ok_or(STALE)?;
            let routes = network::load(store).await?;
            let work = project_permissions::scope(store, scope, agents::online(&packet, selected));
            let work = token_usage::scope(
                store,
                scope,
                Some(session),
                token_usage::Origin::Desktop,
                work,
            );
            let review = network::scoped(routes, work).await?;
            let label = format!(
                "{:?} · {}",
                selected.provider,
                selected.model.as_deref().unwrap_or_default()
            );
            (review, Some(label))
        }
    };
    let report = Report {
        packet,
        model: used,
        review,
    };
    let proj = project.to_owned();
    let current = model_for_review(store, session).await;
    store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            let load = || {
                Desk::load(&tx, &proj, session, current.as_ref())?.ok_or_else(|| STALE.to_string())
            };
            let desk = load()?;
            desk.guard(study, &revision)?;
            desk.append(&tx, None, &report)?;
            let value = load()?.view(&tx, None)?;
            tx.commit().map_err(db)?;
            Ok(value)
        })
        .await
}

#[tauri::command]
pub(crate) async fn review_panel(
    project_path: String,
    session_id: i64,
    request: Request,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Value, String> {
    projects.registered_name(project_path.clone()).await?;
    let _guard = store.session_gate.read().await;
    run_panel(&store, &project_path, session_id, request).await
}
