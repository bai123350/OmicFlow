//! Resolve references against stored, project-bound records. Never scrape a
//! URL out of model prose or send the previous search to a repository again.
use super::{ChatTurn, Conversation, DesktopAgent};
use crate::{
    projects::literature_summary::{belongs_to_project, reference_sources, SummarySource},
    research::{numbers::source_number, pubmed, sources::datasets},
};
use kagent_core::chat::SourceReply;
use serde_json::{json, Value};

mod introduction;
mod title_hint;
pub(super) use introduction::introduce;

#[derive(Default)]
struct Links {
    datasets: bool,
    doi_only: bool,
    number: Option<usize>,
    original: bool,
}

fn references_sources(text: &str) -> bool {
    let mentions = |words: &str| words.split_whitespace().any(|word| text.contains(word));
    let reference = mentions("上面 上文 上述 以上 之前 前面 刚才 刚刚 上次 这些 那些 这个 那个 这批 那批 这几 那几 其中 它们 每个 各个 每一份 每一个 你给我的 你找到的 你列出的 previous above these those each");
    let numbered = text.split_once('[').is_some_and(|(_, tail)| {
        tail.split_once(']')
            .is_some_and(|(n, _)| source_number(n.trim()).is_some())
    }) || text.split_once('第').is_some_and(|(_, tail)| {
        tail.split_once(['个', '条', '篇', '项'])
            .is_some_and(|(n, _)| source_number(n.trim()).is_some())
    });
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
            if request
                .number
                .replace(source_number(number.trim())?)
                .is_some()
            {
                return None;
            }
            rest = tail;
            continue;
        }
        let token = "链接 网址 地址 网页 url urls link links 数据集 dataset datasets doi dois
            文献 论文 文章 题录 来源 检索结果 搜索结果 结果 papers articles sources references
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
            "数据集" | "dataset" | "datasets" => request.datasets = true,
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

fn latest<'a>(
    chat: &'a Conversation,
    project: Option<&str>,
    datasets_only: bool,
) -> Option<&'a ChatTurn> {
    // Select before parsing: an empty or damaged search is never permission
    // to substitute an older set with different citation numbers.
    chat.history().iter().rev().find(|turn| {
        turn.mode != "replay"
            && turn
                .research_tool
                .as_ref()
                .is_some_and(|tool| tool.pubmed_read.is_none())
            && (!datasets_only || dataset_search(turn))
            && belongs_to_project(chat, turn, project)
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

fn selected_records(
    history: &Conversation,
    turn: &ChatTurn,
    project: Option<&str>,
    anchor: &ChatTurn,
) -> Option<Vec<SummarySource>> {
    let mut records = reference_sources(history, turn, project)?;
    if anchor.mode == "replay" {
        let urls = &anchor.source_urls;
        if urls.is_empty() || urls.iter().any(|url| !turn.source_urls.contains(url)) {
            return None;
        }
        records.retain_mut(|row| {
            row.urls.retain(|url| urls.contains(url));
            !row.urls.is_empty()
        });
    }
    Some(records)
}

/// A link reply anchors the visible subset, even when the original search
/// is older than the dialogue window. Only the original supplies titles.
async fn current(
    agent: &DesktopAgent<'_>,
    chat: &Conversation,
    datasets_only: bool,
    depth: usize,
) -> Option<Window> {
    let project = agent.console.project;
    let archived;
    let history = if latest(chat, project, datasets_only).is_none()
        && (depth == usize::MAX
            || chat
                .history()
                .iter()
                .rev()
                .take(depth)
                .any(|t| replay_in_project(chat, t, project)))
    {
        archived = agent.store.active_transcript(agent.session_id).await.ok()?;
        &archived
    } else {
        chat
    };
    let turn = latest(history, project, datasets_only)?;
    let anchor = history
        .history()
        .iter()
        .rev()
        .take(depth)
        .find(|t| t.request_id == turn.request_id || replay_in_project(history, t, project))?;
    let records = selected_records(history, turn, project, anchor)?;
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
    (!records.is_empty()).then(|| Window {
        records,
        datasets: dataset_search(turn),
        task: super::automatic::datasets::task(turn),
    })
}

/// The model can refer to public titles by ID. Addresses stay local and only
/// the actual window sent to this model may be used to resolve its selection.
pub(super) struct Window {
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
        // A result or a discussion of it sets the subject of the next turn.
        // An ordinary reply releases that focus. Only an explicit reference
        // reaches further back into the configured history.
        let depth = if references_sources(&text) { depth } else { 1 };
        let datasets_only = text.contains("数据集") || text.contains("dataset");
        let Self {
            mut records,
            datasets,
            task,
        } = current(agent, chat, datasets_only, depth).await?;
        let count = records.len();
        let mut visible = Vec::new();
        let mut remaining = kagent_core::agent::memory::CONTEXT_BYTES
            .saturating_sub(context.to_string().len() + 128)
            .min(6144);
        records.truncate(limit.unwrap_or(u32::MAX) as usize);
        for row in &records {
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
            "count": count, "records":visible, "kind":if datasets {"datasets"} else {"references"}
        });
        if let Some(task) = &task {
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
        Some(Self {
            records,
            datasets,
            task,
        })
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
        Ok(render(
            Links {
                datasets: self.datasets,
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
        if request.number.is_some_and(|id| id != row.id) {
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
    let kind = if request.datasets {
        "数据集"
    } else {
        "来源"
    };
    let label = if request.doi_only { " DOI" } else { "链接" };
    if urls.is_empty() {
        let which = request
            .number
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
    // Only the bounded snapshot is writable. The same session's archived
    // prefix is available on demand when the original has scrolled out.
    let archived;
    let history = if latest(&chat, project, request.datasets).is_none() {
        archived = agent.store.active_transcript(agent.session_id).await?;
        &archived
    } else {
        &chat
    };
    let records = latest(history, project, request.datasets)
        .and_then(|turn| {
            // A number always addresses the original bibliography. Otherwise
            // continue with the set the user is looking at, even when empty.
            let anchor = history.history().last().filter(|last| {
                request.number.is_none()
                    && !request.original
                    && replay_in_project(history, last, project)
            });
            selected_records(history, turn, project, anchor.unwrap_or(turn))
        })
        .unwrap_or_default();
    let reply = render(request, records, None);
    let turn = chat.replay_source_links(id, binding, question, reply, None);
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
