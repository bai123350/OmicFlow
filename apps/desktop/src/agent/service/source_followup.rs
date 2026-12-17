//! Resolve references against stored, project-bound records. Never scrape a
//! URL out of model prose or send the previous search to a repository again.
use super::{ChatTurn, Conversation, DesktopAgent};
use crate::{
    projects::literature_summary::{belongs_to_project, reference_sources, SummarySource},
    research::{numbers::source_number, pubmed, sources::datasets},
};
use kagent_core::chat::{Action, ResearchFocus, SourceReply};
mod task;
use serde_json::{json, Value};
pub(super) use task::active_origin;
use task::{resolve, Kind};

mod introduction;
mod title_hint;
pub(super) use introduction::introduce;

#[derive(Default)]
struct Links {
    kind: Kind,
    doi_only: bool,
    ids: Vec<usize>,
    original: bool,
}

fn requested_ids(text: &str) -> Vec<usize> {
    let mut ids = Vec::new();
    for (i, marker) in text.match_indices(['第', '[']) {
        let rest = &text[i + marker.len()..];
        let number = if marker == "[" {
            rest.split_once(']')
        } else {
            rest.split_once(['个', '条', '篇', '项', '份'])
        };
        if let Some(id) = number.and_then(|(n, _)| source_number(n.trim())) {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    ids
}

fn changes_topic(text: &str) -> bool {
    [
        "换个话题",
        "换一个话题",
        "换话题",
        "另一个问题",
        "另起话题",
        "new topic",
        "change the subject",
    ]
    .iter()
    .any(|term| text.trim_start().starts_with(term))
}

fn references_sources(text: &str) -> bool {
    let mentions = |words: &str| words.split_whitespace().any(|word| text.contains(word));
    let reference = mentions("上面 上文 上述 以上 之前 前面 刚才 刚刚 上次 这些 那些 这个 那个 这批 那批 这几 那几 其中 它们 每个 各个 每一份 每一个 你给我的 你找到的 你列出的 previous above these those each");
    let numbered = !requested_ids(text).is_empty();
    numbered || (reference && mentions("数据 论文 文献 文章 来源 题录 结果 链接 地址 网址 doi url link dataset paper source reference"))
        || mentions("这些里面 这些中 哪几篇 哪几条 它们中 其中哪些")
}

// Only consume requests consisting entirely of a reference and a request for
// its addresses. Topic qualifiers, new searches and comparisons need routing.
fn link_request(question: &str) -> Option<Links> {
    let text = question.trim().to_ascii_lowercase();
    if text.contains(['\n', '\r', ':', '：'])
        || !["链接", "地址", "网址", "网页", "url", "link", "doi"]
            .iter()
            .any(|term| text.contains(term))
    {
        return None;
    }
    let mut request = Links::default();
    let mut address = false;
    let mut doi = false;
    let mut rest = text.as_str();
    while !rest.is_empty() {
        rest = rest.trim_start_matches([' ', '，', ',', '。', '.', '？', '?', '！', '!']);
        if rest.is_empty() {
            break;
        }
        if let Some(tail) = rest.strip_prefix('第').or_else(|| rest.strip_prefix('[')) {
            let (number, tail) = tail.split_once(['个', '条', '篇', '项', ']'])?;
            let id = source_number(number.trim())?;
            if !request.ids.contains(&id) {
                request.ids.push(id);
            }
            rest = tail;
            continue;
        }
        let token = "链接 网址 地址 网页 url urls link links 数据集 dataset datasets doi dois
            文献 论文 文章 题录 来源 检索结果 搜索结果 结果 papers articles sources references 和 以及 与 、
            上面 上文 上述 以上 之前 前面 前文 前边 刚刚 刚才 上次 上一轮 这些 那些 这批 那批 它们 这个 那个
            原始检索结果 原始清单 最初的检索结果 原来的检索结果
            这几个 那几个 几个 几篇 几条 你 的 给我 给出 给 提供 找到 查到 检索到 搜到 列出 推荐 返回
            请 帮我 麻烦 把 将 发我 发 再 一次 一遍 一下 提取 整理 汇总 罗列 展示 显示
            输出 单独 只要 只 直接 全部 所有 都 出来 来 呢 是什么 在哪里 有哪些 吗
            please give show list extract send me all the for of to these those previous above you found"
            .split_whitespace()
            .filter(|token| rest.starts_with(token))
            .max_by_key(|token| token.len())?;
        match token {
            "是什么" if !references_sources(&text) => return None,
            "链接" | "网址" | "地址" | "网页" | "url" | "urls" | "link" | "links" => {
                address = true
            }
            "doi" | "dois" => doi = true,
            "数据集" | "dataset" | "datasets" => request.kind = Kind::Datasets,
            "文献" | "论文" | "文章" | "题录" | "papers" | "articles"
                if request.kind != Kind::Datasets =>
            {
                request.kind = Kind::Papers
            }
            "原始检索结果" | "原始清单" | "最初的检索结果" | "原来的检索结果" => {
                request.original = true
            }
            _ => {}
        }
        rest = &rest[token.len()..];
    }
    request.doi_only = doi && !address;
    (doi || address).then_some(request)
}

fn dataset_search(turn: &ChatTurn) -> bool {
    turn.research_tool.as_ref().is_some_and(|tool| {
        tool.label == "数据集检索"
            || datasets::SOURCES.iter().any(|source| {
                tool.label == source.title
                    || tool
                        .database_searches
                        .iter()
                        .any(|s| s.database == source.id)
                    || tool
                        .source_providers
                        .iter()
                        .any(|s| s.providers.iter().any(|p| p == source.id))
            })
    })
}

pub(super) fn replay_in_project(
    chat: &Conversation,
    turn: &ChatTurn,
    project: Option<&str>,
) -> bool {
    if turn.action != kagent_core::chat::Action::Research || turn.mode != "replay" {
        return false;
    }
    let Some(binding) = turn
        .request_id
        .as_deref()
        .and_then(|id| chat.review_binding(id))
    else {
        return false;
    };
    // Local link extraction and model-filtered links use different bindings.
    binding == json!(["source-links", project]).to_string()
        || belongs_to_project(chat, turn, project)
}

async fn current(
    agent: &DesktopAgent<'_>,
    chat: &Conversation,
    datasets_only: bool,
    depth: usize,
    original: bool,
) -> Option<Window> {
    let kind = if datasets_only {
        Kind::Datasets
    } else {
        Kind::Any
    };
    let resolved = resolve(agent, chat, kind, depth).await.ok()??;
    let turn = resolved.turn();
    let records = resolved.records(agent.console.project, original)?;
    // Do not forward local library titles, custom connector output, or
    // arbitrary text from the intervening replies.
    let providers = &turn.research_tool.as_ref()?.source_providers;
    for row in &records {
        let origin = providers.iter().find(|p| p.id == row.id)?;
        if row.urls.is_empty()
            || origin.providers.is_empty()
            || !origin
                .providers
                .iter()
                .all(|id| id == "pubmed" || crate::research::sources::find(id).is_some())
        {
            return None;
        }
    }
    let origin = turn.request_id.clone()?;
    (!records.is_empty()).then(|| Window {
        origin,
        selection: if original {
            None
        } else {
            resolved.selection.clone()
        },
        awaiting_clarification: resolved.awaiting_clarification,
        records,
        datasets: dataset_search(turn),
        task: super::automatic::datasets::task(turn),
    })
}

/// The model can refer to public titles by ID. Addresses stay local and only
/// the actual window sent to this model may be used to resolve its selection.
pub(super) struct Window {
    origin: String,
    selection: Option<Vec<usize>>,
    awaiting_clarification: bool,
    records: Vec<SummarySource>,
    datasets: bool,
    task: Option<kagent_core::agent::research_loop::DatasetSearch>,
}

impl Window {
    pub(super) async fn attach(
        agent: &DesktopAgent<'_>,
        chat: &Conversation,
        question: &str,
        limit: Option<u32>,
        context: &mut Value,
    ) -> Option<Self> {
        let depth = crate::session_context::dialogue();
        let text = question.to_ascii_lowercase();
        if depth == 0 {
            return None;
        }
        if changes_topic(&text) {
            return None;
        }
        let depth = if references_sources(&text) { depth } else { 1 };
        let datasets_only = text.contains("数据集") || text.contains("dataset");
        let ids = requested_ids(&text);
        let mut window = current(agent, chat, datasets_only, depth, !ids.is_empty()).await?;
        if !ids.is_empty() {
            window.records.retain(|r| ids.contains(&r.id));
            if window.records.len() != ids.len() {
                return None;
            }
            window.selection = Some(ids);
        }
        let Self {
            records,
            datasets,
            task,
            awaiting_clarification,
            ..
        } = &mut window;
        let count = records.len();
        let mut visible = Vec::new();
        let mut remaining = kagent_core::agent::memory::CONTEXT_BYTES
            .saturating_sub(context.to_string().len() + 128)
            .min(6144);
        records.truncate(limit.unwrap_or(u32::MAX) as usize);
        for row in records.iter() {
            let item = json!({"id":row.id,"title":row.title});
            let Some(left) = remaining.checked_sub(item.to_string().len() + 1) else {
                break;
            };
            remaining = left;
            visible.push(item);
        }
        if visible.is_empty() {
            return None;
        }
        records.truncate(visible.len());
        context["previous_sources"] = json!({
            "count": count, "records":visible, "kind":if *datasets {"datasets"} else {"references"}
        });
        if *awaiting_clarification {
            context["previous_sources"]["awaiting_clarification"] = json!(true);
        }
        if let Some(task) = task {
            let directions: Vec<_> = task
                .groups
                .iter()
                .map(|g| {
                    let ids: Vec<_> = records
                        .iter()
                        .filter(|r| g.ids.contains(&r.id))
                        .map(|r| r.id)
                        .collect();
                    json!({"topic":g.label,"count":g.ids.len(),"visible_ids":ids})
                })
                .collect();
            let state =
                json!({"directions":directions,"minimum":task.minimum,"per_topic":task.per_topic});
            if let Some(left) = remaining.checked_sub(state.to_string().len() + 18) {
                remaining = left;
                context["previous_sources"]["dataset_task"] = state;
            }
        }
        if let Some(turn) = chat
            .history()
            .last()
            .filter(|t| replay_in_project(chat, t, agent.console.project) && t.agent_run.is_some())
        {
            if let Some(message) = chat.source_discussion().filter(|_| records.len() == count) {
                let discussion = json!({
                    "question":crate::research::byte_prefix(&turn.user, 480),
                    "reply":crate::research::byte_prefix(message, 1600)
                });
                if discussion.to_string().len() + 16 <= remaining {
                    context["previous_sources"]["discussion"] = discussion;
                }
            }
        }
        Some(window)
    }

    pub(super) fn focus(&self, ids: Option<Vec<usize>>, pending: bool) -> ResearchFocus {
        ResearchFocus {
            origin: self.origin.clone(),
            selection: ids.or_else(|| self.selection.clone()),
            awaiting_clarification: pending,
        }
    }

    pub(super) fn discussion_focus(&self, plan: &kagent_core::chat::Plan) -> Option<ResearchFocus> {
        if !matches!(plan.action, Action::Discuss | Action::Clarify) {
            return None;
        }
        let pending = plan.action == Action::Clarify;
        let ids = requested_ids(plan.message.as_deref().unwrap_or_default());
        // A plain answer may identify a subset even when it omits the ids field.
        // Infer only unambiguous, explicit references to rows actually shown.
        let subset = (!pending
            && !ids.is_empty()
            && ids
                .iter()
                .all(|id| self.records.iter().any(|r| r.id == *id)))
        .then_some(ids);
        Some(self.focus(subset, pending))
    }

    pub(super) fn selected(
        mut self,
        ids: &[usize],
        discussion: Option<&str>,
    ) -> Result<SourceReply, String> {
        self.records.retain(|row| ids.contains(&row.id));
        if ids.is_empty() || ids.len() != self.records.len() {
            return Err("模型选择的来源编号无效，请指定上文中的来源编号。".into());
        }
        if discussion.is_some_and(|body| requested_ids(body).iter().any(|id| !ids.contains(id))) {
            return Err("来源说明中的编号与已选记录不一致，请重新生成。".into());
        }
        Ok(render(
            Links {
                kind: if self.datasets {
                    Kind::Datasets
                } else {
                    Kind::Papers
                },
                ..Links::default()
            },
            self.records,
            discussion,
        ))
    }
}

fn address(url: &str) -> String {
    if url.starts_with("https://doi.org/") {
        format!("\nDOI：{url}")
    } else if let Some(pmid) = pubmed::id_from_url(url) {
        format!("\nPMID {pmid} · {url}")
    } else {
        format!("\n来源链接：{url}")
    }
}

fn render(request: Links, records: Vec<SummarySource>, discussion: Option<&str>) -> SourceReply {
    let mut seen = std::collections::HashSet::new();
    let mut urls = Vec::new();
    let mut answer = String::new();
    for row in records {
        if !request.ids.is_empty() && !request.ids.contains(&row.id) {
            continue;
        }
        let mut lines = String::new();
        for url in row.urls {
            if !seen.insert(url.clone()) {
                continue;
            }
            if request.doi_only && !url.starts_with("https://doi.org/") {
                continue;
            }
            lines.push_str(&address(&url));
            urls.push(url);
        }
        if !lines.is_empty() {
            answer.push_str(&format!("\n\n[{}] {}{lines}", row.id, row.title));
        }
    }
    let kind = match request.kind {
        Kind::Datasets => "数据集",
        Kind::Papers => "文献",
        Kind::Any => "来源",
    };
    let label = if request.doi_only { " DOI" } else { "链接" };
    if urls.is_empty() {
        let which = request
            .ids
            .first()
            .map(|id| format!("第 {id} 条"))
            .unwrap_or_default();
        answer = format!("当前项目和会话最近的{kind}检索中，{which}没有可核对的{label}。");
    } else if let Some(message) = discussion {
        answer.insert_str(0, &format!("{message}\n\n来源"));
    } else {
        answer.insert_str(0, &format!("上次检索的{kind}{label}，沿用原编号。"));
    }
    SourceReply {
        answer,
        urls,
        discussion: discussion.map(|text| crate::research::byte_prefix(text, 1600).to_owned()),
    }
}

pub(super) async fn try_links(
    agent: &DesktopAgent<'_>,
    question: &str,
    request_id: Option<&str>,
) -> Result<Option<ChatTurn>, String> {
    let Some(request) = link_request(question) else {
        return Ok(None);
    };
    let id = request_id.ok_or("提取链接需要有效的请求编号，请重新发送。")?;
    let _running = agent.store.start_review(id)?;
    agent.store.verify_session(agent.session_id).await?;
    let (revision, mut chat) = agent.store.load().await?;
    let project = agent.console.project;
    let binding = json!(["source-links", project]).to_string();
    if let Some(turn) = chat.cached_review(id, &binding, question)? {
        return Ok(Some(turn));
    }
    let resolved = resolve(agent, &chat, request.kind, usize::MAX).await?;
    let original = request.original || !request.ids.is_empty();
    let mut records = resolved
        .as_ref()
        .and_then(|r| r.records(project, original))
        .unwrap_or_default();
    if !request.ids.is_empty() {
        records.retain(|r| request.ids.contains(&r.id));
    }
    let selected: Vec<_> = records
        .iter()
        .filter(|r| {
            !request.doi_only || r.urls.iter().any(|url| url.starts_with("https://doi.org/"))
        })
        .map(|r| r.id)
        .collect();
    let origin = resolved.and_then(|r| r.turn().request_id.clone());
    let reply = render(request, records, None);
    let turn = chat.replay_source_links(id, binding, question, reply, None);
    if let Some(origin) = origin {
        chat.set_research_focus(ResearchFocus {
            origin,
            selection: Some(selected),
            awaiting_clarification: false,
        });
    }
    agent.store.save(revision, chat).await?;
    Ok(Some(turn))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dataset_links_resolve_only_extractions() {
        for question in [
            "把上面你给我的几个数据集的文献地址提取出来给我",
            "上面那些数据集的链接是什么？",
            "请将这些数据集的链接单独发我",
            "把这几个数据集的地址列出来",
            "刚才的论文 DOI 呢？",
            "来源 [3] 的链接",
            "List the links for the datasets you found.",
        ] {
            assert!(link_request(question).is_some(), "{question}");
        }
        for question in [
            "DOI 是什么？",
            "什么是数据集链接？",
            "链接是什么？",
            "不要给我链接",
            "链接为什么打不开？",
            "数据集链接怎么提取？",
            "重新检索这些数据集的链接",
            "请搜索肺癌数据集网址",
            "给出这些文献的 DOI 并比较",
            "帮我下载数据集",
            "这些数据集里哪些与肝癌有关？",
            "给我一个链接示例",
        ] {
            assert!(link_request(question).is_none(), "{question}");
        }
    }
}
