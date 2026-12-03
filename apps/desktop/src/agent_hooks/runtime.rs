use super::*;
use kagent_core::chat::trace::{ExecutionTrace, StepSource, StepState};
use std::time::{Duration, Instant};

pub(crate) struct TurnHooks {
    project: String,
    session: i64,
    request: String,
}

#[derive(Default)]
struct Counts {
    total: usize,
    failed: usize,
    omitted: usize,
}
impl Counts {
    fn from_trace(trace: Option<&ExecutionTrace>) -> Self {
        let Some(trace) = trace else {
            return Self::default();
        };
        let mut counts = Self {
            omitted: trace.omitted_steps,
            ..Self::default()
        };
        for step in &trace.steps {
            if !matches!(
                step.source,
                Some(StepSource::Research | StepSource::Skill | StepSource::PowerShell)
            ) {
                continue;
            }
            match step.state {
                StepState::Succeeded => counts.total += 1,
                StepState::Failed => {
                    counts.total += 1;
                    counts.failed += 1;
                }
                _ => {}
            }
        }
        counts
    }
}

struct Selected {
    config: Config,
    commands: Vec<CommandHook>,
    notice: Option<&'static str>,
}

fn selected(conn: &Connection, project: &str, event: Event) -> Result<Selected, String> {
    conn.execute_batch(SCHEMA).map_err(db)?;
    let (_, config) = latest(conn)?;
    let mut commands: Vec<_> = config
        .hooks
        .iter()
        .filter(|h| h.enabled && h.event == event)
        .cloned()
        .collect();
    let mut notice = None;
    if let Some(digest) = trust(conn, project)? {
        match parse_file(project) {
            Ok(file) if file.digest == digest => commands.extend(
                file.hooks
                    .into_iter()
                    .filter(|h| h.enabled && h.event == event),
            ),
            _ => notice = Some("项目钩子文件已改变或不可用，已暂停该来源。"),
        }
    }
    Ok(Selected {
        config,
        commands,
        notice,
    })
}

enum Claim {
    New,
    Finished,
    Denied,
}
fn claim(conn: &Connection, key: &str) -> Result<Claim, String> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS desktop_hook_claims(fingerprint TEXT PRIMARY KEY,state TEXT NOT NULL)").map_err(db)?;
    if conn
        .execute(
            "INSERT OR IGNORE INTO desktop_hook_claims(fingerprint,state) VALUES(?1,'running')",
            [key],
        )
        .map_err(db)?
        == 1
    {
        return Ok(Claim::New);
    }
    let state: String = conn
        .query_row(
            "SELECT state FROM desktop_hook_claims WHERE fingerprint=?1",
            [key],
            |r| r.get(0),
        )
        .map_err(db)?;
    Ok(if state == "ok" {
        Claim::Finished
    } else {
        Claim::Denied
    })
}

impl TurnHooks {
    pub(crate) async fn begin(
        store: &ChatStore,
        project: Option<&str>,
        session: Option<i64>,
        request: Option<&str>,
    ) -> Result<Self, String> {
        let session = match session {
            Some(id) => id,
            None => {
                store
                    .run(|conn| {
                        crate::storage::sessions::initialize(&conn).map_err(db)?;
                        conn.query_row(
                            "SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL",
                            [],
                            |r| r.get(0),
                        )
                        .map_err(db)
                    })
                    .await?
            }
        };
        let context = Self {
            project: project.unwrap_or_default().to_owned(),
            session,
            request: request
                .filter(|s| kagent_core::agent::valid_request_id(s))
                .map(str::to_owned)
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        };
        context
            .event(
                store,
                Event::UserPromptSubmit,
                "submitted",
                Counts::default(),
            )
            .await?;
        Ok(context)
    }
    pub(crate) async fn finish(&self, store: &ChatStore, ok: bool, trace: Option<&ExecutionTrace>) {
        // A completed research receipt remains valid if an optional observer fails.
        let _ = self
            .event(
                store,
                Event::Stop,
                if ok { "completed" } else { "failed" },
                Counts::from_trace(trace),
            )
            .await;
    }

    async fn event(
        &self,
        store: &ChatStore,
        event: Event,
        status: &'static str,
        counts: Counts,
    ) -> Result<(), String> {
        let project = self.project.clone();
        let selected = store
            .run(move |conn| selected(&conn, &project, event))
            .await?;
        let summary = event == Event::Stop
            && selected.config.summary
            && counts.failed >= usize::from(selected.config.min_failures)
            && counts.failed * 100 >= counts.total * usize::from(selected.config.failure_percent);
        if selected.commands.is_empty() && !summary && selected.notice.is_none() {
            return Ok(());
        }
        let identity = serde_json::to_vec(&(&self.project, self.session, &self.request, event))
            .map_err(|_| "钩子请求无效。")?;
        let key = format!("{:x}", Sha256::digest(identity));
        let claim_key = key.clone();
        match store.run(move |conn| claim(&conn, &claim_key)).await? {
            Claim::Finished => return Ok(()),
            Claim::Denied => {
                return Err("相同请求已被钩子阻止、正在执行或上次中断，请检查钩子运行记录。".into())
            }
            Claim::New => {}
        }
        let mut notes = Vec::new();
        if let Some(notice) = selected.notice {
            notes.push(notice.to_owned());
        }
        if summary {
            notes.push(format!(
                "已记录的 {} 个完成工具步骤中有 {} 个失败（{}%）。省略的轨迹步骤为 {} 个。",
                counts.total,
                counts.failed,
                counts.failed * 100 / counts.total,
                counts.omitted
            ));
        }
        let data = EventData {
            hook_event_name: event,
            session_id: self.session,
            status,
            completed_tools: counts.total,
            failed_tools: counts.failed,
            omitted_steps: counts.omitted,
        };
        let mut denied = false;
        let mut failed = false;
        let deadline = Instant::now() + Duration::from_secs(20);
        let credentials = CredentialSnapshot::read();
        for hook in selected.commands {
            if crate::project_permissions::ensure(
                store,
                Some(&self.project),
                crate::project_permissions::Capability::Hooks,
            )
            .await
            .is_err()
            {
                notes.push("当前执行权限已阻止运行本机钩子。".into());
                failed = true;
                denied = event == Event::UserPromptSubmit;
                break;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            let outcome = if remaining.is_zero() {
                process::Outcome::TimedOut
            } else if hook.validate(&credentials).is_err() {
                process::Outcome::Failed
            } else {
                process::run(&hook, &data, remaining).await
            };
            let label = if credentials.contains_key(&hook.name) {
                "本机钩子"
            } else {
                &hook.name
            };
            let receipt = match outcome {
                process::Outcome::Passed => "通过",
                process::Outcome::Blocked => "请求阻止",
                process::Outcome::TimedOut => "超时",
                process::Outcome::Failed => "执行失败",
            };
            notes.push(format!("{label} · {receipt}"));
            if outcome != process::Outcome::Passed {
                failed = true;
                if event == Event::UserPromptSubmit {
                    denied = true;
                    break;
                }
            }
        }
        let note = notes.join("\n");
        let state = if denied {
            "blocked"
        } else if failed {
            "warning"
        } else {
            "ok"
        };
        let project = self.project.clone();
        let request = self.request.clone();
        let session = self.session;
        store.run(move |mut conn| {
            let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db)?;
            tx.execute("UPDATE desktop_hook_claims SET state=?2 WHERE fingerprint=?1",params![key,if denied{"blocked"}else{"ok"}]).map_err(db)?;
            tx.execute("INSERT INTO desktop_hook_events(project,session,request,event,state,note) VALUES(?1,?2,?3,?4,?5,?6)",
                params![project,session,request,event.label(),state,note]).map_err(db)?;
            tx.execute("DELETE FROM desktop_hook_events WHERE id NOT IN (SELECT id FROM desktop_hook_events ORDER BY id DESC LIMIT 128)",[]).map_err(db)?;
            tx.commit().map_err(db)
        }).await?;
        if denied {
            Err("提交钩子已阻止本轮操作，请在「钩子」中查看结果。".into())
        } else {
            Ok(())
        }
    }
}
