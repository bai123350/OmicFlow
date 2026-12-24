//! Resolve references against stored, project-bound records. Never scrape a
//! URL out of model prose or send the previous search to a repository again.
use super::{ChatTurn, Conversation, DesktopAgent};
use crate::{
    models::LinkKind,
    projects::literature_summary::{belongs_to_project, reference_sources, SummarySource},
    research::{numbers::source_number, pubmed, sources::datasets},
};
use kagent_core::chat::{Action, ResearchFocus, SourceReply};
mod context;
mod joint;
mod selection;
mod task;
use selection::Selection;
use serde_json::{json, Value};
pub(super) use task::active_origin;
use task::{resolve, Kind, Lookup};

const DISCOVERY_NOTICE: &str = "最近一次是联合检索。请到课题工作台查看进度和结果。如需回看之前的清单，请指定之前的文献或数据集。";

mod introduction;
mod title_hint;
pub(super) use introduction::introduce;

#[derive(Default)]
struct Links {
    kind: Kind,
    status_only: bool,
    lane: Option<&'static str>,
    target: LinkKind,
    selection: Selection,
    original: bool,
}

pub(super) fn changes_topic(text: &str) -> bool {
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

fn references_sources(text: &str, selection: &Selection) -> bool {
    let mentions = |words: &str| words.split_whitespace().any(|word| text.contains(word));
    let reference = mentions("上面 上文 上述 以上 之前 前面 刚才 刚刚 上次 这些 那些 这个 那个 这批 那批 这几 那几 其中 它们 每个 各个 每一份 每一个 你给我的 你找到的 你列出的 previous above these those each");
    let numbered = selection.explicit();
    numbered || (reference && mentions("数据 论文 文献 文章 来源 题录 结果 链接 地址 网址 doi url link dataset paper source reference"))
        || mentions("这些里面 这些中 哪几篇 哪几条 它们中 其中哪些")
}

// Ordinals and requests for links can also refer to the current discussion.
// Reopen an older search only if the question identifies a research list.
fn names_search(text: &str, kind: Kind) -> bool {
    kind != Kind::Any
        || [
            "题录",
            "检索结果",
            "搜索结果",
            "原始清单",
            "references",
            "search results",
        ]
        .iter()
        .any(|name| text.contains(name))
}

// Only consume requests consisting entirely of a reference and a request for
// its addresses. Topic qualifiers, new searches and comparisons need routing.
fn link_request(question: &str) -> Option<Links> {
    let text = question.trim().to_ascii_lowercase();
    if text.contains(['\n', '\r', ':', '：'])
        || ![
            "链接",
            "地址",
            "网址",
            "网页",
            "记录页",
            "入口",
            "url",
            "link",
            "doi",
        ]
        .iter()
        .any(|term| text.contains(term))
    {
        return None;
    }
    let mut request = Links {
        kind: Kind::from_question(&text),
        selection: Selection::parse(&text)?,
        ..Links::default()
    };
    let mut address = false;
    let mut doi = false;
    let mut ncbi = false;
    let mut geo = false;
    let mut example = false;
    let mut lookup = false;
    let mut conjunction = false;
    let mut rest = text.as_str();
    while !rest.is_empty() {
        rest = rest.trim_start_matches([' ', '，', ',', '。', '.', '？', '?', '！', '!']);
        if rest.is_empty() {
            break;
        }
        if let Some((_, tail)) = selection::group(rest) {
            rest = tail;
            if let Some(next) = rest.trim_start().strip_prefix(selection::RANGE) {
                selection::group(next.trim_start())?;
                rest = next.trim_start();
            }
            continue;
        }
        let token = "链接 网址 地址 网页 url urls link links 数据集 dataset datasets doi dois
            ncbi geo 官方 官网 原始数据库 数据库 原库 记录页 入口 对应 相关 每个 各自 分别
            查找 查 找 搜 查询 搜索 检索
            类似于 类似 比如 例如 像 这种 这样的 那样的 这类 那种 那就 我要 我想要 我需要 能不能 能否 可以
            only like similar official repository page pages and
            文献 主文献 反例 反例线索 论文 文章 题录 来源 检索结果 搜索结果 结果 papers articles sources references 和 以及 与 、
            上面 上文 上述 以上 之前 前面 前文 前边 刚刚 刚才 上次 上一轮 这些 那些 这批 那批 它们 这个 那个
            原始检索结果 原始清单 最初的检索结果 原来的检索结果
            除 除了 除去 去掉 排除 剔除 除外 以外 之外 其余 其他 剩下
            这几个 那几个 几个 几篇 几条 你 的 给我 给出 给 提供 找到 查到 检索到 搜到 列出 推荐 返回
            请 帮我 麻烦 把 将 发我 发 再 一次 一遍 一下 提取 整理 汇总 罗列 展示 显示
            输出 单独 只要 只 直接 全部 所有 都 出来 来 呢 是什么 在哪里 有哪些 吗
            最近 最新 这一批 这次 本次
            please give show list extract send me all the for of to these those previous above you found
            this batch latest recent from results"
            .split_whitespace()
            .filter(|token| rest.starts_with(token))
            .max_by_key(|token| token.len())?;
        match token {
            "是什么" if !references_sources(&text, &request.selection) => return None,
            "除" | "除了" | "除去" | "去掉" | "排除" | "剔除" | "除外" | "以外" | "之外"
            | "其余" | "其他" | "剩下"
                if request.selection.exclude.is_empty() =>
            {
                return None
            }
            "链接" | "网址" | "地址" | "网页" | "记录页" | "入口" | "url" | "urls" | "link"
            | "links" | "page" | "pages" => address = true,
            "ncbi" => ncbi = true,
            "geo" => geo = true,
            "查找" | "查" | "找" | "搜" | "查询" | "搜索" | "检索" => lookup = true,
            "类似于" | "类似" | "比如" | "例如" | "像" | "like" | "similar" => {
                example = true
            }
            "这种" | "这样的" | "那样的" | "这类" | "那种" if ncbi || geo => {
                example = true
            }
            "和" | "以及" | "与" | "and" => conjunction = true,
            "doi" | "dois" => doi = true,
            "题录" if request.kind == Kind::Any => request.kind = Kind::Papers,
            "主文献" => request.lane = Some("primary"),
            "反例" | "反例线索" => request.lane = Some("counter"),
            "原始检索结果" | "原始清单" | "最初的检索结果" | "原来的检索结果" => {
                request.original = true
            }
            _ => {}
        }
        rest = &rest[token.len()..];
    }
    if (example && !(ncbi || geo))
        || (doi && (ncbi || geo))
        || (lookup
            && (!references_sources(&text, &request.selection)
                || text.contains("再找")
                || text.contains("再查")))
    {
        return None;
    }
    if geo {
        if request.kind == Kind::Papers {
            return None;
        }
        request.kind = Kind::Datasets;
    }
    request.target = if example {
        LinkKind::Repository
    } else if geo {
        LinkKind::Geo
    } else if ncbi {
        LinkKind::Ncbi
    } else if doi && !(address && conjunction) {
        LinkKind::Doi
    } else {
        LinkKind::All
    };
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

pub(super) async fn summary_scope<'a>(
    agent: &DesktopAgent<'_>,
    chat: &'a Conversation,
    question: &str,
) -> Result<Option<(std::borrow::Cow<'a, Conversation>, ResearchFocus)>, String> {
    let text = question.to_ascii_lowercase();
    let kind = Kind::from_question(&text);
    let mut lookup = kind.lookup(&text);
    lookup.include_reads = kind != Kind::Datasets;
    let Some(resolved) = resolve(agent, chat, lookup, usize::MAX).await? else {
        if kind == Kind::Papers
            && chat
                .history()
                .iter()
                .rev()
                .any(|t| dataset_search(t) && belongs_to_project(chat, t, agent.console.project))
        {
            return Err("当前项目没有可核对的论文，请指定需要总结的资料。".into());
        }
        return Ok(None);
    };
    if resolved.is_discovery() {
        return Err(DISCOVERY_NOTICE.into());
    }
    let origin = resolved
        .turn()
        .request_id
        .clone()
        .ok_or("无法核对检索编号。")?;
    let requested = Selection::parse(&text).ok_or("请核对来源编号或范围。")?;
    let selection = if requested.explicit() {
        let mut rows = resolved
            .records(agent.console.project, requested.original())
            .ok_or("无法核对检索编号。")?;
        requested.retain(&mut rows);
        if !requested.missing(&rows).is_empty() {
            return Err("所选编号不在该检索结果中，请核对编号。".into());
        }
        Some(rows.iter().map(|r| r.id).collect())
    } else {
        resolved.selection
    };
    Ok(Some((
        resolved.history,
        ResearchFocus {
            origin,
            selection,
            awaiting_clarification: false,
        },
    )))
}

async fn current(
    agent: &DesktopAgent<'_>,
    chat: &Conversation,
    lookup: Lookup,
    depth: usize,
    original: bool,
) -> Result<Option<Window>, String> {
    Ok(resolve(agent, chat, lookup, depth)
        .await?
        .and_then(|resolved| verified_window(resolved, agent.console.project, original)))
}

fn verified_window(
    resolved: task::Resolved<'_>,
    project: Option<&str>,
    original: bool,
) -> Option<Window> {
    use kagent_core::agent::research_loop::ResearchToolStatus;
    let turn = resolved.turn();
    let tool = turn.research_tool.as_ref()?;
    let task = super::automatic::datasets::task(turn);
    // An empty *search* is still an observation. Distinguish it from an
    // invalid receipt or an empty selection within a nonempty search.
    let empty_search = turn.action == Action::Research
        && turn.source_urls.is_empty()
        && tool.source_providers.is_empty()
        && matches!(
            tool.status,
            ResearchToolStatus::NoResults | ResearchToolStatus::Failed
        )
        && task.as_ref().is_some_and(|t| {
            t.records.as_ref().is_some_and(Vec::is_empty)
                && !t.groups.is_empty()
                && t.groups.iter().all(|group| group.ids.is_empty())
        })
        && resolved.selection.as_ref().is_none_or(Vec::is_empty);
    let records = if empty_search {
        Vec::new()
    } else {
        resolved.records(project, original)?
    };
    // Do not forward local library titles, custom connector output, or
    // arbitrary text from the intervening replies.
    let providers = &tool.source_providers;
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
    (empty_search || !records.is_empty()).then(|| Window {
        origin,
        selection: if original {
            None
        } else {
            resolved.selection.clone()
        },
        awaiting_clarification: resolved.awaiting_clarification,
        records,
        datasets: dataset_search(turn),
        status: tool.status,
        task,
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
    status: kagent_core::agent::research_loop::ResearchToolStatus,
    task: Option<kagent_core::agent::research_loop::DatasetSearch>,
}

impl Window {
    pub(super) fn dataset_origin(&self) -> Option<&str> {
        self.task.as_ref().map(|_| self.origin.as_str())
    }

    pub(super) async fn attach(
        agent: &DesktopAgent<'_>,
        chat: &Conversation,
        question: &str,
        limit: Option<u32>,
        context: &mut Value,
    ) -> Result<Option<Self>, String> {
        let depth = crate::session_context::dialogue();
        let text = question.to_ascii_lowercase();
        if depth == 0 || changes_topic(&text) {
            return Ok(None);
        }
        let Some(requested) = Selection::parse(&text) else {
            return Ok(None);
        };
        let kind = Kind::from_question(&text);
        let depth = if names_search(&text, kind) && references_sources(&text, &requested) {
            depth
        } else {
            1
        };
        let Some(mut window) =
            current(agent, chat, kind.lookup(&text), depth, requested.original()).await?
        else {
            return Ok(None);
        };
        if requested.explicit() {
            requested.retain(&mut window.records);
            if !requested.missing(&window.records).is_empty() {
                return Ok(None);
            }
            window.selection = Some(window.records.iter().map(|r| r.id).collect());
        }
        let Some(fields) = window.project(chat, agent.console.project, limit, &text) else {
            return Ok(None);
        };
        context["previous_sources"] = fields;
        Ok(Some(window))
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
        // A plain answer may identify a subset even when it omits the ids field.
        // Infer only unambiguous, explicit references to rows actually shown.
        let subset = plan
            .message
            .as_deref()
            .and_then(Selection::parse)
            .filter(|s| {
                !pending
                    && s.original()
                    && s.exclude.is_empty()
                    && s.missing(&self.records).is_empty()
            })
            .map(|s| s.include);
        Some(self.focus(subset, pending))
    }

    pub(super) fn selected(
        mut self,
        ids: &[usize],
        discussion: Option<&str>,
        target: LinkKind,
    ) -> Result<SourceReply, String> {
        self.records.retain(|row| ids.contains(&row.id));
        if ids.is_empty() || ids.len() != self.records.len() {
            return Err("模型选择的来源编号无效，请指定上文中的来源编号。".into());
        }
        if discussion.is_some_and(|body| {
            Selection::parse(body).is_none_or(|s| {
                s.include
                    .iter()
                    .chain(&s.exclude)
                    .any(|id| !ids.contains(id))
            })
        }) {
            return Err("来源说明中的编号与已选记录不一致，请重新生成。".into());
        }
        Ok(render(
            Links {
                target,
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
    let missing = request.selection.missing(&records);
    let label = match request.target {
        LinkKind::Doi => " DOI",
        LinkKind::Geo => " NCBI GEO 链接",
        LinkKind::Ncbi => " NCBI 链接",
        LinkKind::Repository | LinkKind::All => "链接",
    };
    let mut unavailable = Vec::new();
    let mut alternatives = Vec::new();
    for row in records {
        let mut lines = String::new();
        let mut matched = false;
        let mut has_geo = false;
        for url in row.urls {
            let geo = datasets::geo::accession(&url).is_some();
            let include = match request.target {
                LinkKind::Doi => url.starts_with("https://doi.org/"),
                LinkKind::Geo => geo,
                LinkKind::Ncbi => geo || pubmed::id_from_url(&url).is_some(),
                LinkKind::Repository | LinkKind::All => true,
            };
            if !include {
                continue;
            }
            matched = true;
            has_geo |= geo;
            if !seen.insert(url.clone()) {
                continue;
            }
            lines.push_str(&address(&url));
            urls.push(url);
        }
        if !matched {
            unavailable.push(format!("[{}]", row.id));
        } else if request.target == LinkKind::Repository
            && request.kind == Kind::Datasets
            && !has_geo
        {
            alternatives.push(format!("[{}]", row.id));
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
    if urls.is_empty() && unavailable.is_empty() {
        let which = request
            .selection
            .include
            .first()
            .map(|id| format!("第 {id} 条"))
            .unwrap_or_default();
        answer = format!("当前项目和会话最近的{kind}检索中，{which}没有可核对的{label}。");
    } else if let Some(message) = discussion {
        answer.insert_str(0, &format!("{message}\n\n来源"));
    } else if !urls.is_empty() {
        answer.insert_str(0, &format!("上次检索的{kind}{label}，沿用原编号。"));
    }
    if !unavailable.is_empty() {
        if !answer.is_empty() {
            answer.push_str("\n\n");
        }
        answer.push_str(&format!("{} 没有可核对的{label}。", unavailable.join("、")));
    }
    if !alternatives.is_empty() {
        answer.push_str(&format!(
            "\n\n{} 列出的是原仓储记录或 DOI，未核实对应的 NCBI GEO 编号。",
            alternatives.join("、")
        ));
    }
    if request.kind == Kind::Datasets
        && (!alternatives.is_empty()
            || (!unavailable.is_empty()
                && matches!(request.target, LinkKind::Geo | LinkKind::Ncbi)))
        && crate::session_context::dialogue() > 0
    {
        answer.push_str("\n\n想按原来的全部研究方向另找候选，可以发送「换到 GEO 重新查」。");
    }
    if !missing.is_empty() {
        answer.push_str(&format!("\n\n未找到的编号有 {}。", missing.join("、")));
    }
    SourceReply {
        answer,
        urls,
        discussion: discussion.map(|text| crate::research::byte_prefix(text, 1600).to_owned()),
    }
}

pub(super) async fn try_links(
    agent: &DesktopAgent<'_>,
    input: &super::TurnInput<'_>,
    request_id: Option<&str>,
) -> Result<Option<ChatTurn>, String> {
    let question = input.question;
    use crate::storage::studies::joint::{intent, Intent};
    let special = intent(input.intent());
    let mut request = match special {
        Some(Intent::Status) => Links {
            status_only: true,
            ..Links::default()
        },
        Some(Intent::Results) => Links::default(),
        None => match link_request(input.intent()) {
            Some(request) => request,
            None => return Ok(None),
        },
    };
    let id = request_id.ok_or("提取链接需要有效的请求编号，请重新发送。")?;
    let _running = agent.store.start_review(id)?;
    agent.store.verify_session(agent.session_id).await?;
    let (revision, mut chat) = agent.store.load().await?;
    let project = agent.console.project;
    if let Some(origin) = joint::cached_origin(&chat, id) {
        return joint::replay(agent, revision, origin, id, question, request).await;
    }
    let binding = json!(["source-links", project]).to_string();
    if let Some(turn) = chat.cached_review(id, &binding, question)? {
        return Ok(Some(turn));
    }
    let text = input.intent().to_ascii_lowercase();
    let explicit_joint = special.is_some()
        && (text.contains("联合检索")
            || text.contains("study search")
            || text.contains("joint search"));
    let depth = if explicit_joint || request.original || names_search(&text, request.kind) {
        usize::MAX
    } else {
        1
    };
    let mut lookup = request.kind.lookup(&text);
    lookup.joint_only = explicit_joint;
    let resolved = resolve(agent, &chat, lookup, depth).await?;
    if let Some(item) = resolved.as_ref().filter(|r| r.is_discovery()) {
        let origin = item
            .turn()
            .request_id
            .clone()
            .ok_or("无法核对联合检索编号。")?;
        return joint::replay(agent, revision, origin, id, question, request).await;
    }
    if request.lane.is_some() {
        return Err("请在原课题的联合检索之后查询主文献与反例线索。".into());
    }
    if explicit_joint {
        return Err("当前项目和会话中没有可核对的联合检索。".into());
    }
    if special.is_some() {
        return Ok(None);
    }
    if resolved.as_ref().is_some_and(|r| dataset_search(r.turn())) {
        request.kind = Kind::Datasets;
        if request.target == LinkKind::Ncbi {
            request.target = LinkKind::Geo;
        }
    }
    let original = request.original || request.selection.original();
    let mut records = resolved
        .as_ref()
        .and_then(|r| r.records(project, original))
        .unwrap_or_default();
    request.selection.retain(&mut records);
    // Missing addresses do not erase the referent of "那就给我 DOI".
    let selected: Vec<_> = records.iter().map(|r| r.id).collect();
    let reply = render(request, records, None);
    let origin = resolved.and_then(|r| r.turn().request_id.clone());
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
    fn address_types_and_search_verbs_do_not_discard_prior_constraints() {
        for text in [
            "只给我第 2 条数据集的 DOI 地址",
            "给我这些数据集的 DOI 的链接",
            "only DOI links for these datasets",
        ] {
            assert_eq!(link_request(text).unwrap().target, LinkKind::Doi);
        }
        for text in [
            "查一下这些数据集的 NCBI 链接",
            "只给我这类数据集的 NCBI 链接",
        ] {
            assert_eq!(link_request(text).unwrap().target, LinkKind::Ncbi);
        }
        assert_eq!(
            link_request("帮我找上面几个数据集的 GEO 链接")
                .unwrap()
                .target,
            LinkKind::Geo
        );
        assert!(link_request("帮我找 GEO 数据集链接").is_none());
    }

    #[test]
    fn dataset_links_resolve_only_extractions() {
        for question in [
            "把上面你给我的几个数据集的文献地址提取出来给我",
            "上面那些数据集的链接是什么？",
            "请将这些数据集的链接单独发我",
            "把这几个数据集的地址列出来",
            "刚才的论文 DOI 呢？",
            "来源 [3] 的链接",
            "来源 [1]–[3] 的链接",
            "第 1、3 份数据集的链接",
            "第 2 条除外，其余链接给我",
            "List the links for the datasets you found.",
            "给我类似于 NCBI 的链接",
            "只给我这些数据集的 NCBI GEO 链接",
            "请发给我像 NCBI 那样的数据库链接",
            "给我这几个数据集的官方记录页",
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
            "第1个和第3个方向的链接",
            "第3到第1个数据集的链接",
            "再找3个数据集的链接",
            "不要 NCBI 链接",
            "给我找一些类似于 NCBI 的数据库链接",
            "请换到 GEO 重新查找这些数据集的链接",
            "上面哪些数据集有 GEO 链接？",
            "NCBI 的链接是什么？",
            "给我 GEO 的下载链接",
            "给我 2023–2025 年的数据集链接",
        ] {
            assert!(link_request(question).is_none(), "{question}");
        }
    }
}
