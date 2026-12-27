use crate::{models::catalog::ModelProvider, storage::chat::ChatStore};
use chrono::{Days, Local};
use rusqlite::{params, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::future::Future;

pub(crate) mod budget;
mod detail;

const TABLE: &str = "CREATE TABLE IF NOT EXISTS model_usage (
    call_id TEXT PRIMARY KEY, day TEXT NOT NULL, provider TEXT NOT NULL, model TEXT NOT NULL,
    input INTEGER, output INTEGER, cached INTEGER
); CREATE INDEX IF NOT EXISTS model_usage_day ON model_usage(day);";

pub(crate) fn count_before(
    conn: &rusqlite::Connection,
    before: Option<&str>,
) -> Result<u64, String> {
    conn.execute_batch(TABLE).map_err(|e| e.to_string())?;
    conn.query_row(
        "SELECT COUNT(*) FROM model_usage WHERE (?1 IS NULL OR day < ?1)",
        [before],
        |row| row.get(0),
    )
    .map_err(|e| e.to_string())
}

pub(crate) fn delete_before(conn: &rusqlite::Connection, before: &str) -> Result<usize, String> {
    conn.execute("DELETE FROM model_usage WHERE day < ?1", [before])
        .map_err(|e| e.to_string())
}

#[derive(Clone, Copy)]
pub(crate) enum Origin {
    Desktop,
    Remote,
}

#[derive(Clone)]
struct RequestScope {
    store: ChatStore,
    project: Option<String>,
    session: Option<i64>,
    origin: Origin,
}

tokio::task_local! { static SCOPE: RequestScope; }

pub(crate) async fn scope<F: Future>(
    store: &ChatStore,
    project: Option<&str>,
    session: Option<i64>,
    origin: Origin,
    work: F,
) -> F::Output {
    // Legacy desktop callers can omit the ID. Resolve it once while chat_send
    // holds its session gate. A remote request always uses its pinned session.
    let session = if session.is_none() && matches!(origin, Origin::Desktop) {
        store
            .run(|conn| {
                conn.query_row(
                    "SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(|e| e.to_string())
            })
            .await
            .ok()
    } else {
        session.filter(|id| *id > 0)
    };
    SCOPE
        .scope(
            RequestScope {
                store: store.clone(),
                project: project.map(str::to_owned),
                session,
                origin,
            },
            work,
        )
        .await
}

pub(crate) struct Call {
    store: ChatStore,
    id: String,
    provider: ModelProvider,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Counts {
    input: Option<u64>,
    output: Option<u64>,
    cached: Option<u64>,
}

fn counts(provider: ModelProvider, value: &Value) -> Counts {
    let usage = &value["usage"];
    let field = |value: &Value| value.as_u64().filter(|count| *count <= 1_000_000_000);
    if provider == ModelProvider::Anthropic {
        let cached = field(&usage["cache_read_input_tokens"]);
        let written = field(&usage["cache_creation_input_tokens"]);
        let input = field(&usage["input_tokens"])
            .map(|fresh| fresh + cached.unwrap_or(0) + written.unwrap_or(0));
        return Counts {
            input,
            output: field(&usage["output_tokens"]),
            cached,
        };
    }
    let input = field(&usage["prompt_tokens"]);
    let cached = field(&usage["prompt_tokens_details"]["cached_tokens"])
        .or_else(|| field(&usage["prompt_cache_hit_tokens"]));
    Counts {
        input,
        output: field(&usage["completion_tokens"]),
        cached: cached.filter(|value| input.is_some_and(|total| *value <= total)),
    }
}

impl Call {
    #[cfg(test)]
    pub(crate) async fn start(provider: ModelProvider, model: &str) -> Option<Self> {
        Self::prepare(provider, model, None).await.unwrap()
    }

    pub(crate) async fn prepare(
        provider: ModelProvider,
        model: &str,
        estimated: Option<usize>,
    ) -> Result<Option<Self>, String> {
        let Ok(attribution) = SCOPE.try_with(Clone::clone) else {
            return Ok(None);
        };
        let group = budget::group_id();
        let store = attribution.store.clone();
        let id = uuid::Uuid::new_v4().to_string();
        let model = model.to_owned();
        let insert_id = id.clone();
        store
            .run(move |mut conn| {
                let (scope_key, display_path) = budget::attribution(attribution.project.as_deref());
                let origin = match attribution.origin {
                    Origin::Desktop => "desktop",
                    Origin::Remote => "remote",
                };
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|e| e.to_string())?;
                let day = Local::now().date_naive().to_string();
                budget::dispatch(&tx,scope_key.as_deref(),&day,group.as_deref())?;
                tx.execute(
                    "INSERT INTO model_usage(call_id,day,provider,model,scope_key,display_path,session_id,origin,request_state,estimated_input)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'dispatched',?9)",
                    params![insert_id, day, provider.name(), model, scope_key, display_path, attribution.session, origin,estimated],
                )
                .map_err(|e| e.to_string())?;
                tx.commit().map_err(|e| e.to_string())
            })
            .await?;
        Ok(Some(Self {
            store,
            id,
            provider,
        }))
    }

    pub(crate) async fn record(self, bytes: &[u8]) {
        let usage = serde_json::from_slice(bytes)
            .ok()
            .map(|value| counts(self.provider, &value))
            .unwrap_or_default();
        self.finish("settled", usage).await;
    }

    pub(crate) async fn uncertain(self) {
        self.finish("unconfirmed", Counts::default()).await;
    }

    async fn finish(self, state: &'static str, usage: Counts) {
        let id = self.id;
        let _ = self
            .store
            .run(move |conn| {
                conn.execute(
                    "UPDATE model_usage SET input=?1, output=?2, cached=?3,request_state=?5 WHERE call_id=?4",
                    params![usage.input, usage.output, usage.cached, id,state],
                )
                .map_err(|e| e.to_string())?;
                Ok(())
            })
            .await;
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Period {
    Today,
    Week,
    Month,
    All,
}

impl Period {
    fn bounds(&self, today: chrono::NaiveDate) -> Option<(String, String)> {
        let previous_days = match self {
            Self::Today => 0,
            Self::Week => 6,
            Self::Month => 29,
            Self::All => return None,
        };
        today
            .checked_sub_days(Days::new(previous_days))
            .map(|date| (date.to_string(), today.to_string()))
    }
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
struct Totals {
    calls: u64,
    reported_calls: u64,
    input: u64,
    output: u64,
    cached: u64,
    remote_calls: u64,
}

impl Totals {
    fn from_row(row: &rusqlite::Row<'_>, start: usize) -> rusqlite::Result<Self> {
        Ok(Self {
            calls: row.get(start)?,
            reported_calls: row.get(start + 1)?,
            input: row.get(start + 2)?,
            output: row.get(start + 3)?,
            cached: row.get(start + 4)?,
            remote_calls: row.get(start + 5)?,
        })
    }
}

#[derive(Serialize)]
struct Day {
    day: String,
    #[serde(flatten)]
    totals: Totals,
}

#[derive(Serialize)]
struct Model {
    provider: String,
    model: String,
    #[serde(flatten)]
    totals: Totals,
}

#[derive(Serialize)]
pub(crate) struct Report {
    totals: Totals,
    recent_days: Vec<Day>,
    models: Vec<Model>,
    groups: Vec<detail::Group>,
    more: bool,
}

fn summarize(
    conn: &mut rusqlite::Connection,
    bounds: Option<(String, String)>,
    selected: detail::Selection,
) -> Result<Report, String> {
    selected.validate()?;
    detail::migrate(conn)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let (start, end) = bounds.unzip();
    let range = params![start, end, selected.workspace, selected.session_id];
    let query = detail::query;
    let totals = tx
        .query_row(&query("", ""), range, |row| Totals::from_row(row, 0))
        .map_err(|e| e.to_string())?;
    let mut by_day = tx
        .prepare(&query("day,", "GROUP BY day ORDER BY day DESC LIMIT 30"))
        .map_err(|e| e.to_string())?;
    let recent_days = by_day
        .query_map(range, |row| {
            Ok(Day {
                day: row.get(0)?,
                totals: Totals::from_row(row, 1)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let mut by_model = tx
        .prepare(&query(
            "provider, model,",
            "GROUP BY provider, model ORDER BY COUNT(*) DESC, provider, model",
        ))
        .map_err(|e| e.to_string())?;
    let models = by_model
        .query_map(range, |row| {
            Ok(Model {
                provider: row.get(0)?,
                model: row.get(1)?,
                totals: Totals::from_row(row, 2)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let (groups, more) = detail::groups(&tx, &selected, &start, &end)?;
    let result = Report {
        totals,
        recent_days,
        models,
        groups,
        more,
    };
    drop(by_model);
    drop(by_day);
    tx.commit().map_err(|e| e.to_string())?;
    Ok(result)
}

#[tauri::command]
pub(crate) async fn read_token_usage(
    period: Period,
    selection: Option<detail::Selection>,
    store: tauri::State<'_, ChatStore>,
) -> Result<Report, String> {
    let bounds = period.bounds(Local::now().date_naive());
    store
        .run(move |mut conn| summarize(&mut conn, bounds, selection.unwrap_or_default()))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn detached_reports_do_not_create_records_and_count_unreported_calls_separately() {
        let directory = tempfile::tempdir().unwrap();
        let store = ChatStore::new(directory.path().into());
        assert!(Call::start(ModelProvider::Custom, "detached")
            .await
            .is_none());
        scope(&store, None, None, Origin::Desktop, async {
            let first = Call::start(ModelProvider::Custom, "test-model").await.unwrap();
            first.record(br#"{"usage":{"prompt_tokens":12,"completion_tokens":4,"prompt_tokens_details":{"cached_tokens":7}}}"#).await;
            let _unreported = Call::start(ModelProvider::Anthropic, "missing").await.unwrap();
        }).await;
        let reopened = ChatStore::new(directory.path().into());
        let report = reopened
            .run(|mut conn| summarize(&mut conn, None, Default::default()))
            .await
            .unwrap();
        assert_eq!(
            report.totals,
            Totals {
                calls: 2,
                reported_calls: 1,
                input: 12,
                output: 4,
                cached: 7,
                remote_calls: 0
            }
        );
        assert_eq!(report.recent_days.len(), 1);
        assert_eq!(report.models.len(), 2);
        let today = report.recent_days[0]
            .day
            .parse::<chrono::NaiveDate>()
            .unwrap();
        for other in [today.pred_opt().unwrap(), today.succ_opt().unwrap()] {
            let bounds = Period::Today.bounds(other);
            let outside = reopened
                .run(move |mut conn| summarize(&mut conn, bounds, Default::default()))
                .await
                .unwrap();
            assert_eq!(outside.totals, Totals::default());
        }
    }

    #[test]
    fn anthropic_cache_is_included_in_input_while_openai_cache_is_a_subset() {
        let anthropic = json!({"usage":{"input_tokens":12,"cache_creation_input_tokens":4,"cache_read_input_tokens":7,"output_tokens":3}});
        assert_eq!(
            counts(ModelProvider::Anthropic, &anthropic),
            Counts {
                input: Some(23),
                output: Some(3),
                cached: Some(7)
            }
        );
        let impossible =
            json!({"usage":{"prompt_tokens":2,"completion_tokens":-1,"prompt_cache_hit_tokens":7}});
        assert_eq!(
            counts(ModelProvider::Custom, &impossible),
            Counts {
                input: Some(2),
                output: None,
                cached: None
            }
        );
    }
}
