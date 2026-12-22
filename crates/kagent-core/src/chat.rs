//! Conversation history and resource reasoning shared by the desktop and CLI.
//! Only the local dispatcher can record a job assignment or its results.
mod planner;
#[cfg(test)]
mod tests;
pub mod trace;

use crate::agent::research_loop::{
    DatabaseSearch, PubmedBibliography, ResearchToolActivity, ResearchToolStatus, SearchKind,
    SourceProviders,
};
use crate::monitor::{Availability, HostStatus};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

type Fleet = BTreeMap<String, HostStatus>;
const HISTORY: usize = 16;
const DISPLAY_HOSTS: usize = 8;
const DISCUSSION_PREFIX: &str = "一般说明（本轮未读取主机数据）\n";
const REPLY_CHARS: usize = 1400;

pub(crate) fn dialogue_excerpt(text: &str, limit: usize) -> String {
    if text.chars().nth(limit).is_none() {
        return text.to_owned();
    }
    let head_len = limit / 2;
    let mut excerpt: String = text.chars().take(head_len).collect();
    let tail: Vec<_> = text.chars().rev().take(limit - head_len - 1).collect();
    excerpt.push('…');
    excerpt.extend(tail.into_iter().rev());
    excerpt
}

#[derive(Debug, Clone, Copy, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    ListHosts,
    InspectHost,
    RankHosts,
    Help,
    Clarify,
    #[default]
    Unsupported,
    Discuss,
    Dispatch,
    JobReport,
    Research,
    LiteratureSearch,
    Memory,
}

impl Action {
    pub fn is_local_research(self) -> bool {
        matches!(self, Self::Research | Self::LiteratureSearch)
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Metric {
    Cpu,
    MemoryAvailable,
    Load,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    Min,
    Max,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub action: Action,
    pub host: Option<String>,
    pub metric: Option<Metric>,
    pub order: Option<Order>,
    pub message: Option<String>,
}

impl Plan {
    fn new(action: Action) -> Self {
        Self {
            action,
            host: None,
            metric: None,
            order: None,
            message: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Evidence {
    pub host: String,
    pub last_success_ms: Option<u64>,
    pub status: String,
    pub stale: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatTurn {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_trace: Option<trace::ExecutionTrace>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_urls: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_run: Option<crate::agent::research_loop::AgentRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub research_tool: Option<crate::agent::research_loop::ResearchToolActivity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default)]
    pub action: Action,
    pub user: String,
    pub answer: String,
    pub mode: String,
    pub evidence: Vec<Evidence>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ArchivedTurn {
    #[serde(flatten)]
    turn: ChatTurn,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    review_binding: Option<String>,
}

/// The display text includes the bibliography. Only the separate, bounded
/// discussion may be reused as dialogue on the next model request.
pub struct SourceReply {
    pub answer: String,
    pub urls: Vec<String>,
    pub discussion: Option<String>,
}

/// Active task cursor, serialized atomically with this session. The original
/// receipt owns project binding, titles, addresses, groups and pagination.
/// None selects the entire receipt. Some([]) is an explicitly empty result.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResearchFocus {
    pub origin: String,
    pub selection: Option<Vec<usize>>,
    pub awaiting_clarification: bool,
}

/// The same scope controls what the model can see and where its reply belongs.
#[derive(Clone, Copy, Default)]
pub struct DialogueScope<'a> {
    pub project: Option<&'a str>,
    pub depth: usize,
    pub new_topic: bool,
}

/// Relative offsets survive eviction and prepending the read-only archive.
/// Missing metadata on legacy turns never establishes project ownership.
#[derive(Clone, Serialize, Deserialize)]
struct DialogueBinding {
    offset: usize,
    project: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct DiscussionAnchor {
    replay_id: String,
    origin: String,
    selection: Option<Vec<usize>>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Conversation {
    turns: Vec<ChatTurn>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    dialogue_bindings: Vec<DialogueBinding>,
    // The desktop commits evicted turns to the session transcript in the same
    // transaction as the bounded working snapshot.
    #[serde(skip)]
    evicted_turns: Option<Vec<ArchivedTurn>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reading_bibliography: Option<ReadingBibliography>,
    focus: Option<String>,
    metric: Option<Metric>,
    // Keep the most recent local receipt or remote request ID addressable after
    // general dialogue rolls out of the model's history window.
    latest_task: Option<ChatTurn>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    project_plans: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    review_bindings: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_discussion: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    discussion_anchor: Option<DiscussionAnchor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    research_focus: Option<ResearchFocus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    paper_source: Option<PaperSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    literature_cursor: Option<LiteratureCursor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    literature_excerpts: Option<LiteratureCursor>,
}

#[derive(Clone, Serialize, Deserialize)]
struct ReadingBibliography {
    request_id: String,
    bibliography: PubmedBibliography,
}

#[derive(Clone, Serialize, Deserialize)]
struct LiteratureCursor {
    project: Option<String>,
    request_id: String,
    payload: Value,
}

#[derive(Clone, Serialize, Deserialize)]
struct PaperSource {
    project: Option<String>,
    material: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pubmed_abstract_start: Option<usize>,
}

pub fn validate_question(question: &str) -> Result<&str, String> {
    let q = question.trim();
    if q.is_empty() || q.len() > 4096 {
        Err("请输入问题，单条最多 4096 字节。".into())
    } else {
        Ok(q)
    }
}

fn status_name(s: &HostStatus) -> &'static str {
    match s.status {
        Availability::Pending => "等待采样",
        Availability::Ok => "采样成功",
        Availability::Degraded => "采样异常",
        Availability::Unreachable => "连续采样失败",
    }
}

fn evidence(host: &str, s: &HostStatus) -> Evidence {
    Evidence {
        host: host.into(),
        last_success_ms: s.last_success_ms,
        status: status_name(s).into(),
        stale: s.stale,
    }
}

impl Metric {
    fn label(self) -> &'static str {
        match self {
            Self::Cpu => "CPU 使用率",
            Self::MemoryAvailable => "可用内存",
            Self::Load => "1 分钟负载",
        }
    }

    fn value(self, s: &HostStatus) -> Option<f64> {
        if s.stale || s.status != Availability::Ok || s.last_success_ms.is_none() {
            return None;
        }
        let sample = s.resources.as_ref()?;
        match self {
            Self::Cpu => sample.cpu_percent,
            Self::Load => sample.load_one,
            Self::MemoryAvailable => sample.memory_available_bytes.map(|v| v as f64),
        }
        .filter(|v| v.is_finite() && *v >= 0.0)
    }

    fn format(self, value: f64) -> String {
        match self {
            Self::Cpu => format!("{value:.1}%"),
            Self::MemoryAvailable => format!("{:.2} GiB", value / (1024_f64.powi(3))),
            Self::Load => format!("{value:.2}"),
        }
    }

    fn reading(self, state: &HostStatus) -> String {
        self.value(state)
            .map(|value| self.format(value))
            .unwrap_or_else(|| "缺少有效样本".into())
    }
}

impl Conversation {
    pub fn record_assignment(
        &mut self,
        request_id: &str,
        question: &str,
        answer: String,
        assigned: &[String],
        sources: &Fleet,
    ) -> ChatTurn {
        self.focus = match assigned {
            [host] if sources.contains_key(host) => Some(host.clone()),
            _ => None,
        };
        let turn = ChatTurn {
            source_urls: Vec::new(),
            agent_run: None,
            execution_trace: None,
            research_tool: None,
            request_id: Some(request_id.to_owned()),
            action: Action::Dispatch,
            user: question.to_owned(),
            answer,
            mode: "local".into(),
            evidence: assigned
                .iter()
                .filter_map(|h| sources.get(h).map(|s| evidence(h, s)))
                .collect(),
        };
        self.remember(turn)
    }

    fn remember(&mut self, turn: ChatTurn) -> ChatTurn {
        if turn.request_id.is_some() || turn.action.is_local_research() {
            self.latest_task = Some(turn.clone());
        } else if self.latest_task.is_none() {
            // Older saved sessions only have a bounded turns array.
            self.latest_task = self.latest_task().cloned();
        }
        self.append_turn(turn)
    }

    fn append_turn(&mut self, turn: ChatTurn) -> ChatTurn {
        self.dialogue_bindings.retain_mut(|entry| {
            entry.offset = entry.offset.saturating_add(1);
            entry.offset < HISTORY
        });
        if matches!(turn.action, Action::Discuss | Action::Clarify) {
            self.dialogue_bindings.push(DialogueBinding {
                offset: 0,
                project: None,
            });
        }
        // A link-only projection or clarification can preserve the last
        // explanation, but only if the same verified focus is restored.
        if self.research_focus.is_none()
            || self.discussion_anchor.is_none()
            || (turn.mode != "replay" && !matches!(turn.action, Action::Discuss | Action::Clarify))
        {
            self.clear_source_discussion();
        }
        // A link projection can carry an active cursor through this append.
        // It stays inaccessible until the caller restores the same focus.
        let projecting = self
            .literature_projection(&turn)
            .is_some_and(|cursor| self.literature_cursor(cursor.project.as_deref()).is_some());
        // Only a new receipt can start a task. Projections and model replies
        // explicitly carry a verified cursor through the same save operation.
        self.research_focus = turn.request_id.as_ref().and_then(|origin| {
            turn.research_tool
                .as_ref()
                .filter(|tool| tool.pubmed_read.is_none())?;
            Some(ResearchFocus {
                origin: origin.clone(),
                selection: None,
                awaiting_clarification: false,
            })
        });
        if let Some(read) = turn
            .research_tool
            .as_ref()
            .and_then(|tool| tool.pubmed_read.as_ref())
        {
            let origin = &read.bibliography_request_id;
            let retained = self.reading_bibliography.as_ref().is_some_and(|saved| {
                &saved.request_id == origin
                    && saved.bibliography.pmid(read.source_id) == Some(read.pmid.as_str())
            });
            if !retained {
                self.reading_bibliography = self
                    .pubmed_bibliography(origin)
                    .filter(|bib| bib.pmid(read.source_id) == Some(read.pmid.as_str()))
                    .map(|bib| ReadingBibliography {
                        request_id: origin.clone(),
                        bibliography: bib.clone(),
                    });
            }
        } else if !projecting {
            self.reading_bibliography = None;
        }
        // A numbered read still belongs to its bibliography. Reading an older
        // receipt must never attach the newer search's cursor to that receipt.
        if !projecting
            && !self
                .reading_bibliography
                .as_ref()
                .zip(self.literature_cursor.as_ref())
                .is_some_and(|(origin, cursor)| {
                    origin.request_id == cursor.request_id
                        && origin.bibliography.project == cursor.project
                })
        {
            self.literature_cursor = None;
        }
        self.paper_source = None;
        self.turns.push(turn.clone());
        if self.turns.len() > HISTORY {
            let evicted = self.turns.drain(..self.turns.len() - HISTORY);
            if let Some(archive) = &mut self.evicted_turns {
                archive.extend(evicted.map(|turn| {
                    ArchivedTurn {
                        review_binding: turn
                            .request_id
                            .as_ref()
                            .and_then(|id| self.review_bindings.get(id))
                            .cloned(),
                        turn,
                    }
                }));
            }
        }
        self.review_bindings.retain(|id, _| {
            self.turns
                .iter()
                .chain(self.latest_task.iter())
                .any(|turn| turn.request_id.as_ref() == Some(id))
        });
        if self.literature_excerpts.as_ref().is_some_and(|saved| {
            !self.review_bindings.contains_key(&saved.request_id)
                && !self.reading_bibliography.as_ref().is_some_and(|reading| {
                    reading.request_id == saved.request_id
                        && reading.bibliography.project == saved.project
                })
        }) {
            self.literature_excerpts = None;
        }
        turn
    }
    pub fn history(&self) -> &[ChatTurn] {
        &self.turns
    }

    pub fn track_evicted_turns(&mut self) {
        self.evicted_turns.get_or_insert_with(Vec::new);
    }

    pub fn take_evicted_turns(&mut self) -> Vec<ArchivedTurn> {
        self.evicted_turns
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// Reconstruct a read-only transcript for display and export.
    pub fn with_earlier_turns(mut self, earlier: Vec<ArchivedTurn>) -> Self {
        if earlier.is_empty() {
            return self;
        }
        let mut turns = Vec::with_capacity(earlier.len() + self.turns.len());
        let mut conflicting_ids = Vec::new();
        for archived in earlier {
            if let (Some(id), Some(binding)) = (&archived.turn.request_id, archived.review_binding)
            {
                if self
                    .review_bindings
                    .get(id)
                    .is_some_and(|other| *other != binding)
                {
                    conflicting_ids.push(id.clone());
                } else {
                    self.review_bindings.insert(id.clone(), binding);
                }
            }
            turns.push(archived.turn);
        }
        // A reused ID with different scopes cannot establish ownership.
        for id in conflicting_ids {
            self.review_bindings.remove(&id);
        }
        turns.append(&mut self.turns);
        self.turns = turns;
        self
    }

    pub fn review_binding(&self, request_id: &str) -> Option<&str> {
        self.review_bindings.get(request_id).map(String::as_str)
    }

    /// Restore only the citation map, so consecutive reads can still use the
    /// original numbering without appending the archived turn or its cursor.
    pub fn restore_archived_bibliography(&mut self, archived: ArchivedTurn) {
        let turn = archived.turn;
        if turn.action != Action::Research || turn.mode == "replay" {
            return;
        }
        if let (Some(request_id), Some(bibliography)) = (
            turn.request_id,
            turn.research_tool.and_then(|tool| tool.pubmed_bibliography),
        ) {
            self.reading_bibliography = Some(ReadingBibliography {
                request_id,
                bibliography,
            });
        }
    }

    /// A saved bibliography in this conversation, or the one still in use
    /// by consecutive abstract reads after its original turn rolled out.
    pub fn pubmed_bibliography(&self, request_id: &str) -> Option<&PubmedBibliography> {
        self.turns
            .iter()
            .rev()
            .find(|turn| {
                turn.action == Action::Research
                    && turn.mode != "replay"
                    && turn.request_id.as_deref() == Some(request_id)
            })
            .and_then(|turn| turn.research_tool.as_ref()?.pubmed_bibliography.as_ref())
            .or_else(|| {
                self.reading_bibliography
                    .as_ref()
                    .filter(|saved| saved.request_id == request_id)
                    .map(|saved| &saved.bibliography)
            })
    }

    /// The receipt supplying citation numbers to an implicit follow-up.
    pub fn current_pubmed_bibliography_id(&self) -> Option<&str> {
        let turn = self.turns.last()?;
        let tool = turn.research_tool.as_ref()?;
        if turn.action != Action::Research || turn.mode == "replay" {
            return None;
        }
        if tool.pubmed_bibliography.is_some() {
            return turn.request_id.as_deref();
        }
        let read = tool.pubmed_read.as_ref()?;
        self.pubmed_bibliography(&read.bibliography_request_id)
            .filter(|bib| bib.pmid(read.source_id) == Some(read.pmid.as_str()))?;
        Some(&read.bibliography_request_id)
    }

    pub fn attach_execution_trace(&mut self, trace: trace::ExecutionTrace) {
        let Some(last) = self.turns.last_mut() else {
            return;
        };
        if let Some(task) = self.latest_task.as_mut() {
            if task.action == last.action
                && task.request_id == last.request_id
                && task.user == last.user
                && task.answer == last.answer
            {
                task.execution_trace = Some(trace.clone());
            }
        }
        last.execution_trace = Some(trace);
    }

    /// Only the immediately preceding paper receipt supplies material for a follow-up.
    pub fn remember_paper_source(&mut self, project: Option<&str>, material: String) {
        self.set_paper_source(project, material, None);
    }

    /// Called by the PubMed adapter after formatting its verified citation and abstract.
    pub fn remember_pubmed_paper_source(&mut self, project: Option<&str>, material: String) {
        let abstract_start = material.find("\n\n").map(|offset| offset + 2);
        self.set_paper_source(project, material, abstract_start);
    }

    fn set_paper_source(
        &mut self,
        project: Option<&str>,
        material: String,
        pubmed_abstract_start: Option<usize>,
    ) {
        if !material.trim().is_empty()
            && material.len() <= crate::agent::research::MAX_PAPER_MATERIAL_BYTES
        {
            self.paper_source = Some(PaperSource {
                project: project.map(str::to_owned),
                material,
                pubmed_abstract_start,
            });
        }
    }

    pub fn paper_source(&self, project: Option<&str>) -> Option<&str> {
        self.paper_source
            .as_ref()
            .filter(|source| source.project.as_deref() == project)
            .map(|source| source.material.as_str())
    }

    pub fn pubmed_paper_source(&self, project: Option<&str>) -> Option<(&str, usize)> {
        let material = self.paper_source(project)?;
        let start = self.paper_source.as_ref()?.pubmed_abstract_start?;
        (material.get(..start)?.ends_with("\n\n") && start < material.len())
            .then_some((material, start))
    }

    /// Fill an old cache entry or certify its exact material under its original project.
    pub fn restore_pubmed_paper_source(&mut self, project: Option<&str>, material: String) {
        if self.paper_source.as_ref().is_none_or(|saved| {
            saved.pubmed_abstract_start.is_none()
                && saved.project.as_deref() == project
                && saved.material == material
        }) {
            self.remember_pubmed_paper_source(project, material);
        }
    }

    fn last_literature_request(&self) -> Option<&str> {
        self.turns
            .last()
            .filter(|turn| turn.action.is_local_research() && turn.mode != "replay")?
            .request_id
            .as_deref()
    }

    /// A fresh receipt can create a cursor. A later read can only enrich
    /// the cursor already held by the same receipt in the same project.
    pub fn remember_literature_cursor(
        &mut self,
        project: Option<&str>,
        request_id: &str,
        payload: Value,
    ) {
        if self.last_literature_request() == Some(request_id)
            || self
                .literature_cursor_for_receipt(project, request_id)
                .is_some()
        {
            self.literature_cursor = Some(LiteratureCursor {
                project: project.map(str::to_owned),
                request_id: request_id.to_owned(),
                payload,
            });
        }
    }

    fn literature_projection(&self, turn: &ChatTurn) -> Option<&LiteratureCursor> {
        let cursor = self.literature_cursor.as_ref()?;
        let focus = self.research_focus()?;
        let id = turn.request_id.as_deref()?;
        (turn.mode == "replay"
            && turn.action == Action::Research
            && id != focus.origin
            && !turn.source_urls.is_empty()
            && self.review_binding(id).is_some()
            && !focus.awaiting_clarification
            && !focus.selection.as_ref().is_some_and(Vec::is_empty)
            && cursor.request_id == focus.origin)
            .then_some(cursor)
    }

    /// A replay never owns the cursor. Callers using it must also validate
    /// both the projection and the original receipt in the active project.
    pub fn replayed_literature_origin(&self) -> Option<&str> {
        Some(&self.literature_projection(self.turns.last()?)?.request_id)
    }

    pub fn literature_cursor(&self, project: Option<&str>) -> Option<&Value> {
        let cursor = self.literature_cursor.as_ref()?;
        (cursor.project.as_deref() == project
            && (self.last_literature_request() == Some(cursor.request_id.as_str())
                || self.current_pubmed_bibliography_id() == Some(cursor.request_id.as_str())
                || self.replayed_literature_origin() == Some(cursor.request_id.as_str())))
        .then_some(&cursor.payload)
    }

    pub fn literature_cursor_for_receipt(&self, project: Option<&str>, id: &str) -> Option<&Value> {
        self.literature_cursor(project).filter(|_| {
            self.literature_cursor
                .as_ref()
                .is_some_and(|cursor| cursor.request_id == id)
        })
    }

    /// A bounded set of host excerpts may outlive paging, including after an
    /// exhausted search. Keep only the latest, bound to its original receipt.
    pub fn remember_literature_excerpts(&mut self, project: Option<&str>, id: &str, rows: Value) {
        if self.last_literature_request() == Some(id) && self.review_binding(id).is_some() {
            self.literature_excerpts = Some(LiteratureCursor {
                project: project.map(str::to_owned),
                request_id: id.to_owned(),
                payload: rows,
            });
        }
    }

    pub fn literature_excerpts(&self, project: Option<&str>, id: &str) -> Option<&Value> {
        let saved = self.literature_excerpts.as_ref()?;
        (saved.project.as_deref() == project && saved.request_id == id).then_some(&saved.payload)
    }

    pub(crate) fn paper_comment(
        &mut self,
        question: &str,
        action: Action,
        answer: String,
        run: crate::agent::research_loop::AgentRun,
    ) -> ChatTurn {
        self.remember(ChatTurn {
            user: question.into(),
            action,
            answer,
            mode: "model".into(),
            request_id: None,
            evidence: Vec::new(),
            source_urls: Vec::new(),
            agent_run: Some(run),
            execution_trace: None,
            research_tool: None,
        })
    }
    pub fn focus(&self) -> Option<&str> {
        self.focus.as_deref()
    }

    /// Job targeting requires evidence in the immediately preceding reply.
    /// A sticky topic from an older discussion cannot authorize new work.
    pub fn dispatch_focus(&self) -> Option<&str> {
        let last = self.turns.last()?;
        match (last.action, last.evidence.as_slice()) {
            (Action::InspectHost | Action::ListHosts, [one]) => Some(&one.host),
            (Action::RankHosts, [first, ..]) => Some(&first.host),
            (Action::Dispatch, [one]) if self.focus() == Some(&one.host) => Some(&one.host),
            _ => None,
        }
    }

    pub fn record_job_report(&mut self, question: &str, answer: String) -> ChatTurn {
        self.local_turn(Action::JobReport, question, answer)
    }

    pub fn record_experiment_run(
        &mut self,
        id: &str,
        question: &str,
        answer: String,
    ) -> Result<ChatTurn, String> {
        self.record_experiment_turn(id, question, answer, "registered_experiment")
    }

    pub fn record_hypothesis_plan(
        &mut self,
        id: &str,
        question: &str,
        answer: String,
    ) -> Result<ChatTurn, String> {
        self.record_experiment_turn(id, question, answer, "hypothesis_plan")
    }

    fn record_experiment_turn(
        &mut self,
        id: &str,
        question: &str,
        answer: String,
        mode: &str,
    ) -> Result<ChatTurn, String> {
        if let Some(existing) = self
            .history()
            .iter()
            .chain(self.latest_task.iter())
            .find(|turn| turn.request_id.as_deref() == Some(id))
        {
            if existing.mode != mode || existing.user != question {
                return Err("请求编号已用于其他会话操作。".into());
            }
            return Ok(existing.clone());
        }
        Ok(self.remember(ChatTurn {
            request_id: Some(id.to_owned()),
            action: Action::Research,
            user: question.into(),
            answer,
            mode: mode.into(),
            source_urls: Vec::new(),
            evidence: Vec::new(),
            agent_run: None,
            execution_trace: None,
            research_tool: None,
        }))
    }

    pub fn record_research_plan(&mut self, id: &str, question: &str, answer: String) -> ChatTurn {
        self.focus = None;
        self.remember(ChatTurn {
            request_id: Some(id.to_owned()),
            action: Action::Dispatch,
            user: question.to_owned(),
            answer,
            mode: "research_plan".into(),
            source_urls: Vec::new(),
            evidence: Vec::new(),
            agent_run: None,
            execution_trace: None,
            research_tool: None,
        })
    }

    /// Persisted with this conversation so an export can still address its plan
    /// after unrelated dialogue moves past the history window.
    pub fn remember_project_plan(&mut self, project: &str, task: &str) {
        self.project_plans
            .insert(project.to_owned(), task.to_owned());
    }

    pub fn project_plan(&self, project: &str) -> Option<&str> {
        self.project_plans.get(project).map(String::as_str)
    }

    pub fn latest_task(&self) -> Option<&ChatTurn> {
        self.latest_task.as_ref().or_else(|| {
            self.turns
                .iter()
                .rev()
                .find(|t| t.request_id.is_some() || t.action.is_local_research())
        })
    }

    pub fn record_research(&mut self, question: &str, answer: String) -> ChatTurn {
        self.local_turn(Action::Research, question, answer)
    }

    /// Acknowledges acceptance only. The independent study archive owns results.
    pub fn record_discovery(
        &mut self,
        id: &str,
        binding: String,
        question: &str,
        study: i64,
    ) -> ChatTurn {
        self.review_bindings.insert(id.to_owned(), binding);
        self.append_turn(ChatTurn {
            request_id: Some(id.to_owned()),
            action: Action::Research,
            user: question.to_owned(),
            answer: format!(
                "已登记课题 #{study} 的联合检索。文献、反例线索和数据检查将在课题工作台更新。"
            ),
            mode: "study_discovery".into(),
            source_urls: Vec::new(),
            evidence: Vec::new(),
            agent_run: None,
            execution_trace: None,
            research_tool: None,
        })
    }

    /// Device-scoped dialogue never becomes tool evidence or a reusable command.
    pub fn record_spoken_discussion(
        &mut self,
        id: &str,
        binding: String,
        question: &str,
        answer: String,
    ) -> ChatTurn {
        self.review_bindings.insert(id.to_owned(), binding);
        self.append_turn(ChatTurn {
            request_id: Some(id.to_owned()),
            action: Action::Discuss,
            user: question.to_owned(),
            answer,
            mode: "voice_discussion".into(),
            source_urls: Vec::new(),
            evidence: Vec::new(),
            agent_run: None,
            execution_trace: None,
            research_tool: None,
        })
    }

    pub fn record_pubmed(
        &mut self,
        request: Option<(&str, String)>,
        question: &str,
        answer: String,
    ) -> ChatTurn {
        self.record_pubmed_result(request, question, answer, Vec::new(), None)
    }

    pub fn record_pubmed_result(
        &mut self,
        request: Option<(&str, String)>,
        question: &str,
        answer: String,
        source_urls: Vec<String>,
        research_tool: Option<ResearchToolActivity>,
    ) -> ChatTurn {
        let request_id = request.map(|(id, binding)| {
            self.review_bindings.insert(id.to_owned(), binding);
            id.to_owned()
        });
        self.remember(ChatTurn {
            request_id,
            action: Action::Research,
            user: question.to_owned(),
            answer,
            mode: "local".into(),
            source_urls,
            evidence: Vec::new(),
            agent_run: None,
            execution_trace: None,
            research_tool,
        })
    }

    pub fn record_literature_search(&mut self, question: &str, answer: String) -> ChatTurn {
        self.local_turn(Action::LiteratureSearch, question, answer)
    }

    pub fn record_crossref_search(
        &mut self,
        request_id: &str,
        binding: String,
        question: &str,
        answer: String,
        source_urls: Vec<String>,
    ) -> ChatTurn {
        let search = DatabaseSearch::planned("crossref", "Crossref", SearchKind::Topic);
        self.record_crossref_result(request_id, binding, question, answer, source_urls, search)
    }

    pub fn record_crossref_result(
        &mut self,
        request_id: &str,
        binding: String,
        question: &str,
        answer: String,
        source_urls: Vec<String>,
        mut search: DatabaseSearch,
    ) -> ChatTurn {
        // Crossref supplies one validated, unique DOI URL for each accepted record.
        search.page(source_urls.len());
        search.added = source_urls.len();
        let tool = ResearchToolActivity {
            label: "Crossref".into(),
            status: if source_urls.is_empty() {
                ResearchToolStatus::NoResults
            } else {
                ResearchToolStatus::Succeeded
            },
            database_searches: vec![search],
            source_providers: (1..=source_urls.len())
                .map(|id| SourceProviders::single(id, "crossref"))
                .collect(),
            pubmed_bibliography: None,
            pubmed_read: None,
            dataset_search: None,
            can_continue: false,
            continuation_project: None,
            source_relations: Vec::new(),
            synthesis_sources: None,
            source_evidence: None,
        };
        self.review_bindings.insert(request_id.to_owned(), binding);
        self.remember(ChatTurn {
            action: Action::LiteratureSearch,
            mode: "local".into(),
            request_id: Some(request_id.to_owned()),
            user: question.to_owned(),
            answer,
            source_urls,
            research_tool: Some(tool),
            evidence: Vec::new(),
            execution_trace: None,
            agent_run: None,
        })
    }

    pub fn record_literature_review(
        &mut self,
        request_id: &str,
        binding: String,
        question: &str,
        outcome: crate::agent::research_loop::ResearchOutcome,
    ) -> ChatTurn {
        self.record_review(
            Action::LiteratureSearch,
            request_id,
            binding,
            question,
            outcome,
        )
    }

    pub fn record_paper_reading(
        &mut self,
        request_id: &str,
        binding: String,
        question: &str,
        outcome: crate::agent::research_loop::ResearchOutcome,
    ) -> ChatTurn {
        self.record_review(Action::Research, request_id, binding, question, outcome)
    }

    fn record_review(
        &mut self,
        action: Action,
        request_id: &str,
        binding: String,
        question: &str,
        outcome: crate::agent::research_loop::ResearchOutcome,
    ) -> ChatTurn {
        self.review_bindings.insert(request_id.to_owned(), binding);
        self.remember(ChatTurn {
            source_urls: outcome.source_urls,
            request_id: Some(request_id.to_owned()),
            action,
            user: question.to_owned(),
            answer: outcome.answer,
            mode: if outcome.run.iterations > 0 {
                "model"
            } else {
                "local"
            }
            .into(),
            evidence: Vec::new(),
            agent_run: Some(outcome.run),
            execution_trace: None,
            research_tool: outcome.research_tool,
        })
    }

    pub fn cached_review(
        &self,
        id: &str,
        binding: &str,
        question: &str,
    ) -> Result<Option<ChatTurn>, String> {
        let Some(existing) = self
            .turns
            .iter()
            .chain(self.latest_task.iter())
            .find(|turn| turn.request_id.as_deref() == Some(id))
        else {
            return Ok(None);
        };
        if existing.user != question || self.review_binding(id) != Some(binding) {
            return Err("该请求编号已用于其他调研参数，请重新发起任务。".into());
        }
        Ok(Some(existing.clone()))
    }

    /// A projection of saved sources is not a new search or a new task.
    pub fn replay_source_links(
        &mut self,
        id: &str,
        binding: String,
        question: &str,
        reply: SourceReply,
        agent_run: Option<crate::agent::research_loop::AgentRun>,
    ) -> ChatTurn {
        self.review_bindings.insert(id.to_owned(), binding);
        let turn = self.append_turn(ChatTurn {
            request_id: Some(id.to_owned()),
            action: Action::Research,
            mode: "replay".into(),
            user: question.to_owned(),
            answer: reply.answer,
            source_urls: reply.urls,
            evidence: Vec::new(),
            agent_run,
            execution_trace: None,
            research_tool: None,
        });
        if reply.discussion.is_some() {
            self.source_discussion = reply.discussion;
            self.discussion_anchor = None;
        }
        turn
    }

    fn clear_source_discussion(&mut self) {
        self.source_discussion = None;
        self.discussion_anchor = None;
    }

    /// Bind the latest summary to the original records, keeping its rendered
    /// bibliography and evidence out of subsequent dialogue.
    pub fn set_summary_discussion(&mut self, focus: ResearchFocus, discussion: Option<String>) {
        self.source_discussion = discussion;
        self.discussion_anchor = None;
        self.set_research_focus(focus);
    }

    /// Return the actual turn that produced the excerpt, never an intervening
    /// request for links. Older snapshots only stored a last-turn excerpt.
    pub fn source_discussion(&self, depth: usize) -> Option<(&ChatTurn, &str)> {
        let message = self.source_discussion.as_deref()?;
        let mut recent = self.turns.iter().rev().take(depth.min(HISTORY));
        let turn = match &self.discussion_anchor {
            Some(anchor) => {
                let focus = self.research_focus()?;
                if focus.origin != anchor.origin || focus.selection != anchor.selection {
                    return None;
                }
                recent.find(|t| t.request_id.as_ref() == Some(&anchor.replay_id))?
            }
            None => recent.next()?,
        };
        Some((turn, message))
    }

    pub fn research_focus(&self) -> Option<&ResearchFocus> {
        self.research_focus.as_ref()
    }

    pub fn set_research_focus(&mut self, focus: ResearchFocus) {
        if let Some(anchor) = &self.discussion_anchor {
            if anchor.origin != focus.origin || anchor.selection != focus.selection {
                self.clear_source_discussion();
            }
        } else if self.source_discussion.is_some() {
            self.discussion_anchor = self.turns.last().and_then(|turn| {
                Some(DiscussionAnchor {
                    replay_id: turn.request_id.clone()?,
                    origin: focus.origin.clone(),
                    selection: focus.selection.clone(),
                })
            });
        }
        self.research_focus = Some(focus);
        if self.turns.last().is_some_and(|turn| turn.mode == "replay")
            && self.replayed_literature_origin().is_none()
        {
            self.literature_cursor = None;
            self.reading_bibliography = None;
        }
    }

    /// Re-display the saved sources without reissuing the network request or
    /// replacing the original research task with a status question.
    pub fn replay_literature_search(&mut self, question: &str) -> Option<ChatTurn> {
        let mut turn = self
            .latest_task()
            .filter(|t| t.action == Action::LiteratureSearch)?
            .clone();
        turn.user = question.to_owned();
        turn.execution_trace = None;
        // This turn re-displays an old receipt without another model call.
        let iterative = turn.agent_run.take().is_some();
        if iterative || turn.request_id.is_some() {
            turn.mode = "replay".into();
            turn.research_tool = None;
            turn.request_id = None;
        }
        if iterative {
            turn.answer.insert_str(0, "上次调研回执\n");
        }
        Some(self.append_turn(turn))
    }

    pub fn record_memory(&mut self, question: &str, answer: String) -> ChatTurn {
        self.local_turn(Action::Memory, question, answer)
    }

    fn local_turn(&mut self, action: Action, question: &str, answer: String) -> ChatTurn {
        self.local_turn_with_sources(action, question, answer, Vec::new(), None)
    }

    pub fn record_plan_report(
        &mut self,
        question: &str,
        answer: String,
        sources: Vec<String>,
    ) -> ChatTurn {
        self.local_turn_with_sources(Action::JobReport, question, answer, sources, None)
    }

    fn local_turn_with_sources(
        &mut self,
        action: Action,
        question: &str,
        answer: String,
        source_urls: Vec<String>,
        research_tool: Option<ResearchToolActivity>,
    ) -> ChatTurn {
        self.remember(ChatTurn {
            source_urls,
            agent_run: None,
            execution_trace: None,
            research_tool,
            request_id: None,
            action,
            user: question.to_owned(),
            answer,
            mode: "local".into(),
            evidence: Vec::new(),
        })
    }

    /// Planning needs the allowlisted host names and conversational bindings.
    /// Recent general discussion is truncated. Raw tool results and SSH logs
    /// are excluded from provider context.
    pub fn model_context(&self, sources: &Fleet) -> Value {
        self.context_fields(sources, self.recent_dialogue(3))
    }

    pub(crate) fn planning_context(&self, sources: &Fleet, scope: DialogueScope<'_>) -> Value {
        self.context_fields(sources, self.scoped_dialogue(scope, true))
    }

    fn context_fields(&self, sources: &Fleet, dialogue: Vec<Value>) -> Value {
        json!({
            "hosts": sources.keys().take(24).collect::<Vec<_>>(),
            "host_count": sources.len(),
            "focus": self.focus().filter(|h| sources.contains_key(*h)),
            "last_metric": self.metric,
            "recent_dialogue":dialogue,
            "past_turns": self.turns.len().min(HISTORY)
        })
    }

    /// Only bounded excerpts from ordinary dialogue may enter the model context.
    pub fn recent_dialogue(&self, count: usize) -> Vec<Value> {
        self.scoped_dialogue(
            DialogueScope {
                depth: count,
                ..Default::default()
            },
            false,
        )
    }

    pub fn bind_latest_dialogue(&mut self, scope: DialogueScope<'_>) {
        if scope.new_topic {
            self.dialogue_bindings
                .retain(|entry| entry.offset == 0 || entry.project.as_deref() != scope.project);
        }
        if let Some(entry) = self.dialogue_bindings.last_mut().filter(|e| e.offset == 0) {
            entry.project = scope.project.map(str::to_owned);
        }
    }

    fn scoped_dialogue(&self, scope: DialogueScope<'_>, planning: bool) -> Vec<Value> {
        if scope.new_topic {
            return Vec::new();
        }
        let count = scope.depth.min(HISTORY);
        let dialogue: Vec<_> = self
            .dialogue_bindings
            .iter()
            .rev()
            .filter(|e| e.project.as_deref() == scope.project && e.offset < count * 2)
            .filter_map(|e| self.turns.iter().rev().nth(e.offset))
            .filter(|t| matches!(t.action, Action::Discuss | Action::Clarify))
            .filter(|t| t.mode != "voice_discussion")
            .filter(|t| {
                // Older databases may contain explicit tool commands as ordinary dialogue.
                matches!(crate::agent::memory::parse_command(&t.user), Ok(None))
                    && matches!(crate::agent::memory::parse_named_command(&t.user), Ok(None))
                    && !crate::agent::memory::is_scoped_discussion(&t.user)
                    && crate::agent::reports::parse(&t.user).is_none()
                    && crate::agent::reports::parse_export(&t.user).is_none()
                    && crate::agent::research::parse(&t.user).is_none()
                    && crate::agent::research::paper_command(&t.user).is_none()
                    && crate::agent::research::natural_paper_command(&t.user).is_none()
                    && crate::agent::research::pasted_paper_request(&t.user).is_none()
            })
            .filter_map(|t| {
                // For planning, defer any further shortening until the host
                // knows the actual cost of this turn's evidence and tools.
                let (question, reply) = if planning {
                    let prefix = if t.answer.starts_with(DISCUSSION_PREFIX) {
                        DISCUSSION_PREFIX.chars().count()
                    } else {
                        0
                    };
                    (
                        validate_question(&t.user).ok()?.to_owned(),
                        dialogue_excerpt(&t.answer, REPLY_CHARS + prefix),
                    )
                } else {
                    (
                        dialogue_excerpt(&t.user, 160),
                        dialogue_excerpt(&t.answer, 400),
                    )
                };
                Some(json!({"question":question,"reply":reply}))
            })
            .take(count)
            .collect();
        dialogue.into_iter().rev().collect()
    }

    /// Execute only against the fresh fleet supplied by the application for this
    /// turn. Rebind the requested target even if a provider guesses another.
    pub fn apply(
        &mut self,
        plan: Plan,
        question: &str,
        sources: &Fleet,
        mode: &str,
    ) -> Result<ChatTurn, String> {
        let q = validate_question(question)?;
        self.apply_with_run(
            self.local_plan(q, sources),
            Some(plan),
            q,
            sources,
            mode,
            None,
        )
    }

    pub(crate) fn apply_with_run(
        &mut self,
        local: Plan,
        proposal: Option<Plan>,
        question: &str,
        sources: &Fleet,
        mode: &str,
        mut agent_run: Option<crate::agent::research_loop::AgentRun>,
    ) -> Result<ChatTurn, String> {
        let q = validate_question(question)?;
        let general_discussion = local.action == Action::Discuss;
        let plan = local.resolve(q, proposal);
        let named = planner::mentions(q, sources);
        let mut facts = Vec::new();
        let answer = match plan.action {
            Action::Help => r#"输入「检索文献：图神经网络」可用关键词查询 Crossref 书目。要整理本地文件，请输入「在本机的 "C:\papers" 整理文献目录」。如果实验目录有 metrics.csv，发送「在 /srv/experiment 汇总实验指标」即可自动选一台服务器统计数值列。也可以先盘点实验文件，再汇总实验指标。发送「任务结果」看最近的回执，或用「任务列表」找到较早的远端任务，按编号查看结果。"#.into(),
            Action::Unsupported | Action::Dispatch | Action::JobReport | Action::Memory | Action::Research | Action::LiteratureSearch => "当前支持检索 Crossref 书目、整理本机文献目录、查询资源、在远端盘点实验文件、检查磁盘用量或汇总 metrics.csv 的数值列。".into(),
            Action::Discuss => match plan.message.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(message) => {
                    let text: String = message.chars().take(REPLY_CHARS).collect();
                    format!("{DISCUSSION_PREFIX}{text}")
                }
                None => "本地模式支持检索 Crossref 书目、整理本机文献目录和派发已支持的远端科研任务。可从任务示例选择一个需求，或选择云端模型讨论实验设计和分析方法。".into(),
            },
            Action::Clarify if general_discussion => plan.message.as_deref()
                .map(str::trim)
                .filter(|message| !message.is_empty())
                .unwrap_or("请说明希望继续哪项工作。")
                .chars().take(REPLY_CHARS).collect(),
            Action::Clarify if q.contains(crate::agent::node::LOCAL_WINDOWS) && !sources.contains_key(crate::agent::node::LOCAL_WINDOWS) => "本机监测随 Windows 桌面端启动；当前还没有本机样本，请查看本机采样状态后重试。".into(),
            Action::Clarify => "请说明要查看的已添加主机或比较指标，例如「有哪些服务器」「哪台 CPU 使用率最低」。".into(),
            _ if sources.is_empty() => "当前没有已添加的监测主机。添加服务器并取得样本后，就可以查询状态和资源。".into(),
            Action::ListHosts => {
                let hosts = if named.is_empty() { sources.keys().collect() } else { named };
                let count = hosts.len();
                let mut lines = vec![format!("共 {count} 台主机：")];
                for host in hosts.into_iter().take(DISPLAY_HOSTS) {
                    let state = &sources[host];
                    let age = if state.stale { "（旧样本）" } else { "" };
                    let mut line = format!("{host} · {}{age}", status_name(state));
                    if let Some(metric) = plan.metric {
                        line.push_str(&format!(" · {}：{}", metric.label(), metric.reading(state)));
                    }
                    lines.push(line);
                    facts.push(evidence(host, state));
                }
                if count > DISPLAY_HOSTS {
                    lines.push(format!("已显示前 {DISPLAY_HOSTS} 台，可指定主机名继续查询。"));
                }
                if let Some(metric) = plan.metric {
                    self.metric = Some(metric);
                }
                lines.join("\n")
            }
            Action::InspectHost => self.inspect(&plan, &named, sources, &mut facts),
            Action::RankHosts => self.rank(&plan, named, sources, &mut facts),
        };
        if let Some(run) = &mut agent_run {
            if matches!(
                plan.action,
                Action::ListHosts | Action::InspectHost | Action::RankHosts
            ) {
                run.tool_calls = 1;
            }
        }
        let turn = ChatTurn {
            source_urls: Vec::new(),
            agent_run,
            execution_trace: None,
            research_tool: None,
            request_id: None,
            action: plan.action,
            user: q.to_owned(),
            answer,
            mode: mode.chars().take(32).collect(),
            evidence: facts,
        };
        Ok(self.remember(turn))
    }

    fn inspect(
        &mut self,
        plan: &Plan,
        named: &[&String],
        sources: &Fleet,
        facts: &mut Vec<Evidence>,
    ) -> String {
        let target = match named {
            [host] => Some(host.as_str()),
            [] => self
                .focus()
                .filter(|host| sources.contains_key(*host))
                .or_else(|| (sources.len() == 1).then(|| sources.keys().next().unwrap().as_str())),
            _ => None,
        };
        let Some(host) =
            target.filter(|host| plan.host.as_deref().is_none_or(|name| name == *host))
        else {
            return "目标与本轮已绑定的主机不匹配，请提供完整主机名。".into();
        };

        let state = &sources[host];
        let age = if state.stale {
            "（样本已过期）"
        } else {
            ""
        };
        let mut lines = vec![format!("{host} · {}{age}", status_name(state))];
        let metrics = match plan.metric.as_ref() {
            Some(metric) => std::slice::from_ref(metric),
            None => &[Metric::Cpu, Metric::MemoryAvailable, Metric::Load],
        };
        for &metric in metrics {
            lines.push(format!("{}：{}", metric.label(), metric.reading(state)));
        }
        facts.push(evidence(host, state));
        self.focus = Some(host.to_owned());
        self.metric = plan.metric;
        lines.join("\n")
    }

    fn rank<'a>(
        &mut self,
        plan: &Plan,
        named: Vec<&'a String>,
        sources: &'a Fleet,
        facts: &mut Vec<Evidence>,
    ) -> String {
        let (Some(metric), Some(order)) = (plan.metric, plan.order) else {
            return "请指定比较指标和方向，例如「哪台可用内存最多」。".into();
        };
        let hosts = if named.is_empty() {
            sources.keys().collect()
        } else {
            named
        };
        let total = hosts.len();
        let mut candidates: Vec<_> = hosts
            .into_iter()
            .filter_map(|host| metric.value(&sources[host]).map(|value| (host, value)))
            .collect();
        candidates.sort_by(|(a, va), (b, vb)| {
            let by_metric = match order {
                Order::Min => va.total_cmp(vb),
                Order::Max => vb.total_cmp(va),
            };
            by_metric.then_with(|| a.cmp(b))
        });
        self.metric = Some(metric);
        self.focus = candidates.first().map(|(host, _)| (*host).clone());
        if candidates.is_empty() {
            return format!("已检查 {total} 台主机，缺少新鲜且可比较的采样数据，暂时无法排行。");
        }

        let direction = if order == Order::Min {
            "从低到高"
        } else {
            "从高到低"
        };
        let mut lines = vec![format!(
            "按{}{direction}排列（有有效样本 {} / {total} 台）：",
            metric.label(),
            candidates.len()
        )];
        for (host, value) in candidates.into_iter().take(DISPLAY_HOSTS) {
            lines.push(format!("{host} · {}", metric.format(value)));
            facts.push(evidence(host, &sources[host]));
        }
        lines.join("\n")
    }
}
