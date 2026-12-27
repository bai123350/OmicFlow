use super::*;
use serde_json::json;

const FIRST: &str = "https://pubmed.ncbi.nlm.nih.gov/12345/";
const SECOND: &str = "https://doi.org/10.1234/fixture";
const ID: &str = "12345678-1234-4123-8123-123456789000";
fn review(project: Option<&str>) -> (Conversation, ChatTurn) {
    let turn:ChatTurn=serde_json::from_value(json!({
        "action":"research","request_id":ID,"user":"调研公开图算法的评估方法","mode":"model","evidence":[],
        "answer":format!("科研回答 · PubMed\n\n研究 A 对照了两种指标 [1]。\n\n来源\n\n[1] 研究 A · 摘要\nPMID 12345 · {FIRST}\n\n[2] 研究 B · 题录\nDOI：{SECOND}"),
        "source_urls":[FIRST,SECOND],"research_tool":{"label":"PubMed","status":"succeeded","source_providers":[{"id":1,"providers":["pubmed"]}],"synthesis_sources":[{"id":1,"level":"摘要","text_truncated":true}],
        "source_evidence":{"project":project,"sources":[{"id":1,"level":"abstract","title":"研究 A","text":"Scores improved. Validation cohort.","truncated":true,"page":7}],
            "claims":[{"text":"研究 A 对照了两种指标 [1]。","evidence":[{"source_id":1,"relation":"supports","quote":"Scores improved.","condition":"Validation cohort."}],"missing_source_ids":[]}]}}
    })).unwrap();
    let mut chat = Conversation::default();
    let binding = json!(["automatic-research", project, {}, null]).to_string();
    let saved = chat.record_pubmed_result(
        Some((ID, binding)),
        &turn.user,
        turn.answer.clone(),
        turn.source_urls.clone(),
        turn.research_tool.clone(),
    );
    (chat, saved)
}

fn dataset_receipt() -> (Conversation, ChatTurn) {
    let geo = "https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE25";
    let tool = serde_json::from_value(json!({
        "label":"数据集检索", "status":"succeeded",
        "source_providers":[{"id":1,"providers":["datacite"]},{"id":2,"providers":["geo"]}],
        "dataset_search":{
            "groups":[{"label":"GWAS","ids":[1,2],"next_datacite_page":0}],
            "omics":false,"per_topic":false,
            "records":[
                {"id":1,"title":"Dataset A","locator":"DataCite · 10.1234/fixture","url":SECOND},
                {"id":2,"title":"Dataset B","locator":"NCBI GEO · GSE25","url":geo}
            ]
        },
        "source_evidence":{"project":"omics","sources":[
            {"id":1,"title":"Dataset A","level":"bibliography"}
        ]}
    }))
    .unwrap();
    let mut chat = Conversation::default();
    let binding = json!(["automatic-research", "omics", {}, null]).to_string();
    let answer = format!(
        "检索结果\n\n来源\n\n[1] Dataset A · 目录元数据\nDataCite · 10.1234/fixture\nDOI：{SECOND}\n\n[2] Dataset B · 目录元数据\nNCBI GEO · GSE25\n来源链接：{geo}"
    );
    let turn = chat.record_pubmed_result(
        Some((ID, binding)),
        "找 GWAS 数据集",
        answer,
        vec![SECOND.into(), geo.into()],
        Some(tool),
    );
    (chat, turn)
}

#[test]
fn dataset_records_survive_rendering_changes_and_reopening() {
    let (chat, turn) = dataset_receipt();
    let chat: Conversation = serde_json::from_value(json!(chat)).unwrap();
    let mut reopened = chat.history().last().unwrap().clone();
    reopened.answer = "Two datasets found.".into();
    let rows = reference_sources(&chat, &reopened, Some("omics")).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].id, 2);
    assert_eq!(rows[1].title, "Dataset B");
    assert_eq!(rows[1].details, "NCBI GEO · GSE25");
    assert_eq!(rows[1].urls, turn.source_urls[1..]);
    assert_eq!(rows[1].level, "目录元数据");
    assert!(reference_sources(&chat, &reopened, Some("other")).is_none());
    let mut legacy = json!(turn);
    legacy["research_tool"]["dataset_search"]
        .as_object_mut()
        .unwrap()
        .remove("records");
    let legacy: ChatTurn = serde_json::from_value(legacy).unwrap();
    let old = reference_sources(&chat, &legacy, Some("omics")).unwrap();
    assert_eq!(old[1].urls, rows[1].urls);
    assert_eq!(old[1].details, rows[1].details);
}

#[test]
fn dataset_doi_replay_allows_repository_ids_and_renamed_display_labels() {
    let (chat, mut turn) = dataset_receipt();
    turn.answer.clear();
    for provider in ["zenodo", "figshare", "datacite"] {
        let tool = turn.research_tool.as_mut().unwrap();
        tool.source_providers[0].providers = vec![provider.into()];
        let records = tool
            .dataset_search
            .as_mut()
            .unwrap()
            .records
            .as_mut()
            .unwrap();
        records[0].locator = "Repository · 47".into();
        records[1].locator = "Series · GSE25".into();
        let rows = reference_sources(&chat, &turn, Some("omics")).unwrap();
        assert_eq!(rows[0].urls, [SECOND]);
        assert_eq!(rows[1].details, "Series · GSE25");
    }
}

#[test]
fn inconsistent_dataset_records_cannot_fall_back_to_a_valid_rendered_answer() {
    let (chat, turn) = dataset_receipt();
    let original = json!(turn);
    for (path, replacement) in [
        ("/research_tool/dataset_search/records", json!([])),
        ("/research_tool/dataset_search/records/0/id", json!(2)),
        (
            "/research_tool/dataset_search/records/0/title",
            json!("Different title"),
        ),
        (
            "/research_tool/dataset_search/records/1/title",
            json!("Injected\nDOI：..."),
        ),
        ("/research_tool/dataset_search/records/1/url", json!(SECOND)),
        (
            "/research_tool/dataset_search/records/1/locator",
            json!("NCBI GEO · GSE26"),
        ),
        ("/research_tool/dataset_search/groups/0/ids", json!([1, 1])),
        (
            "/research_tool/source_providers/1/providers",
            json!(["pubmed"]),
        ),
        ("/research_tool/source_providers/1/id", json!(1)),
        ("/research_tool/status", json!("stopped")),
        ("/mode", json!("replay")),
    ] {
        let mut raw = original.clone();
        *raw.pointer_mut(path).unwrap() = replacement;
        let changed = serde_json::from_value(raw).unwrap();
        assert!(
            reference_sources(&chat, &changed, Some("omics")).is_none(),
            "{path}"
        );
    }
    let mut null = original;
    null["research_tool"]["dataset_search"]["records"] = serde_json::Value::Null;
    assert!(serde_json::from_value::<ChatTurn>(null).is_err());
}

#[test]
fn missing_passages_have_identical_flags_in_desktop_and_frozen_reports() {
    let project = Some("project A");
    let (chat, mut turn) = review(project);
    let receipt = turn
        .research_tool
        .as_mut()
        .unwrap()
        .source_evidence
        .as_mut()
        .unwrap();
    receipt.sources[0].truncated = false;
    receipt.claims[0].evidence.clear();
    receipt.claims[0].missing_source_ids = vec![1];
    let check = assess(&turn, project).unwrap();
    assert!(!check.uncovered);
    assert_eq!(check.claims[0].missing_source_ids, [1]);
    assert!(!check.claims[0].traceable());
    let view = json!(crate::chat_receipt::ChatReceipt::from_history(
        &turn, &chat, project
    ));
    assert_eq!(view["claim_assessment"], json!(check));
    let other = json!(crate::chat_receipt::ChatReceipt::from_history(
        &turn,
        &chat,
        Some("project B")
    ));
    assert!(other.get("claim_assessment").is_none());
    let doc = render::render(&turn, 1, &turn.user, project).unwrap();
    assert!(doc.markdown.contains("待核实的综述草稿"));
    assert!(doc.markdown.contains("缺少结果证据 [1]"));
    assert!(doc.package.unwrap().contains("缺少结果证据 [1]"));
}

#[test]
fn a_compound_claim_needs_a_passage_for_each_result_even_with_one_doi() {
    let project = Some("project A");
    let (_, mut turn) = review(project);
    let sentence = "甲地用电量下降，乙地成本也下降 [1]。";
    turn.answer = turn.answer.replace("研究 A 对照了两种指标 [1]。", sentence);
    let tool = turn.research_tool.as_mut().unwrap();
    tool.synthesis_sources.as_mut().unwrap()[0].text_truncated = false;
    let saved = tool.source_evidence.as_mut().unwrap();
    saved.sources[0].text = Some("甲地用电量下降。乙地成本也下降。".into());
    saved.sources[0].truncated = false;
    let claim = &mut saved.claims[0];
    claim.text = sentence.into();
    claim.evidence[0].quote = "甲地用电量下降。".into();
    let mut other = claim.evidence[0].clone();
    other.atom = "乙地成本也下降".into();
    claim.evidence.push(other);
    let status = &assess(&turn, project).unwrap().claims[0];
    assert!(!status.traceable());
    assert_eq!(status.located(), 1);
    assert_eq!(status.atoms[0].matched_entries, [0]);
    assert!(status.atoms[1].matched_entries.is_empty());
    let report = render::render(&turn, 2, &turn.user, project).unwrap();
    assert!(report.markdown.contains("分句原文覆盖 1/2"));
    assert!(report.markdown.contains("缺少证据 · 乙地成本也下降"));
    assert!(report
        .package
        .unwrap()
        .contains("已定位原文 · 甲地用电量下降"));
    let second = &mut turn
        .research_tool
        .as_mut()
        .unwrap()
        .source_evidence
        .as_mut()
        .unwrap()
        .claims[0]
        .evidence[1];
    second.quote = "乙地成本也下降。".into();
    let status = &assess(&turn, project).unwrap().claims[0];
    assert!(status.traceable());
    assert_eq!(status.located(), 2);
    assert_eq!(status.supporting_source_ids, [1]);
    assert_eq!(status.atoms[1].matched_entries, [1]);
}

#[test]
fn a_valid_quote_cannot_cover_another_sentence_or_cancel_counterevidence() {
    use kagent_core::agent::research_loop::ClaimRelation;
    let project = Some("project A");
    let (_, mut turn) = review(project);
    let check = assess(&turn, project).unwrap();
    assert_eq!(check.claims[0].truncated_source_ids, [1]);
    assert!(!check.claims[0].traceable());
    let tool = turn.research_tool.as_mut().unwrap();
    tool.synthesis_sources.as_mut().unwrap()[0].text_truncated = false;
    tool.source_evidence.as_mut().unwrap().sources[0].truncated = false;
    let check = assess(&turn, project).unwrap();
    assert!(check.claims[0].traceable());
    assert!(!check.uncovered);
    turn.answer = turn
        .answer
        .replace("\n\n来源", " 另一条主张。未记录的主张 [1]。\n\n来源");
    let check = assess(&turn, project).unwrap();
    assert!(check.uncovered);
    assert_eq!(check.unreviewed_ids, [1]);
    assert!(render::render(&turn, 1, &turn.user, project)
        .unwrap()
        .markdown
        .contains("缺少逐句核对记录"));
    let claim = &mut turn
        .research_tool
        .as_mut()
        .unwrap()
        .source_evidence
        .as_mut()
        .unwrap()
        .claims[0];
    let mut counter = claim.evidence[0].clone();
    counter.relation = ClaimRelation::Contradicts;
    claim.evidence.push(counter);
    let status = &assess(&turn, project).unwrap().claims[0];
    assert!(!status.traceable());
    assert_eq!(status.contrary_source_ids, [1]);
    assert_eq!(status.supporting_source_ids, [1]);
    assert!(render::render(&turn, 1, &turn.user, project)
        .unwrap()
        .markdown
        .contains("有相反证据标注 [1]"));
}

#[test]
fn changed_material_or_ambiguous_identity_cannot_supply_a_passage() {
    let project = Some("project A");
    for damage in ["text", "duplicate", "title", "depth"] {
        let (_, mut turn) = review(project);
        let sources = &mut turn
            .research_tool
            .as_mut()
            .unwrap()
            .source_evidence
            .as_mut()
            .unwrap()
            .sources;
        match damage {
            "text" => sources[0].text = Some("Something else.".into()),
            "duplicate" => sources.push(sources[0].clone()),
            "title" => sources[0].title = "Other title".into(),
            _ => sources[0].level = kagent_core::agent::research_loop::EvidenceLevel::Bibliography,
        }
        let status = &assess(&turn, project).unwrap().claims[0];
        assert!(status.matched_entries.is_empty());
        assert_eq!(status.missing_source_ids, [1]);
        let doc = render::render(&turn, 1, &turn.user, project).unwrap();
        assert!(doc.markdown.contains("缺少结果证据 [1]"));
        assert!(!doc.package.unwrap().contains("支持证据 [1]"));
    }
}

#[test]
fn only_owned_contiguous_citations_can_supply_followups_or_claims() {
    let (chat, mut turn) = review(Some("project A"));
    let rows = sources_for_turn(&chat, &turn, Some("project A")).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].level, "摘要");
    assert!(rows[0].excerpt.is_none());
    assert!(sources_for_turn(&chat, &turn, Some("project B")).is_none());
    let doc = render::render(&turn, 1, &turn.user, Some("project A")).unwrap();
    assert!(
        doc.markdown.contains("研究 A 对照了两种指标")
            && doc.markdown.contains(&format!("<{SECOND}>"))
    );
    assert!(doc.markdown.contains("综述使用 1 条来源") && doc.markdown.contains("（节选）"));
    turn.answer = turn.answer.replace("两种指标 [1]", "捏造论点 [2]");
    let limited = render::render(&turn, 1, &turn.user, Some("project A")).unwrap();
    assert!(!limited.markdown.contains("捏造论点") && limited.markdown.contains("阅读线索"));
    turn.answer = turn.answer.replace("[2] 研究 B", "[3] 研究 B");
    assert!(sources_for_turn(&chat, &turn, Some("project A")).is_none());
    let (_, mut turn) = review(Some("project A"));
    turn.source_urls
        .push("https://doi.org/10.1234/unaccounted".into());
    assert!(sources::parse(&turn).is_none());
}

#[test]
fn only_the_recorded_facet_suffix_can_cite_hits_outside_the_model_window() {
    let project = Some("project A");
    let (_, mut turn) = review(project);
    let summary = "分题检索结果（编号对应各项检索命中的文献）\n校验 · [1] [2]";
    turn.answer = turn
        .answer
        .replace("\n\n来源", &format!("\n\n{summary}\n\n来源"));
    let render = |turn: &ChatTurn| render::render(turn, 1, &turn.user, project).unwrap();
    // A heading in generated prose has no authority to expand the citation set.
    assert!(!render(&turn).markdown.contains("研究 A 对照了"));
    turn.research_tool
        .as_mut()
        .unwrap()
        .source_evidence
        .as_mut()
        .unwrap()
        .facet_summary = Some(summary.into());
    let mut invalid = turn.clone();
    invalid.answer = invalid.answer.replace("两种指标 [1]", "捏造论点 [2]");
    let fallback = render(&invalid);
    assert!(!fallback.markdown.contains("捏造论点"));
    assert!(!fallback.package.unwrap().contains("捏造论点"));
    turn.answer = turn.answer.replace("校验 · [1] [2]", "校验 · [1] [3]");
    turn.research_tool
        .as_mut()
        .unwrap()
        .source_evidence
        .as_mut()
        .unwrap()
        .facet_summary = Some(summary.replace("[2]", "[3]"));
    let doc = render(&turn);
    assert!(doc.markdown.contains("研究 A 对照了"));
    assert!(!doc.markdown.contains("校验 · "));
}

#[test]
fn evidence_from_another_project_is_excluded_even_if_the_source_number_matches() {
    let (chat, mut turn) = review(Some("project A"));
    let receipt = turn
        .research_tool
        .as_mut()
        .unwrap()
        .source_evidence
        .as_mut()
        .unwrap();
    receipt.project = Some("project B".into());
    crate::research::citation_evidence::scope_history(&chat, &mut turn, Some("project A"));
    let doc = render::render(&turn, 1, &turn.user, Some("project A")).unwrap();
    let html = doc.package.unwrap();
    assert!(!html.contains("Scores improved.") && !html.contains("Validation cohort."));
    assert!(html.contains("未留存结果原文"));
    assert!(render::render(&turn, 1, &turn.user, None)
        .unwrap()
        .package
        .is_none());
}

#[tokio::test]
async fn reopening_a_legacy_document_never_attaches_current_evidence() {
    let directory = tempfile::tempdir().unwrap();
    let app = directory.path().join("data");
    let projects = ProjectStore::new(app.clone());
    let project = projects.test_project(directory.path(), "legacy");
    let store = ChatStore::new(app);
    let (chat, _) = review(Some(&project));
    let (rev, _) = store.load().await.unwrap();
    store.save(rev, chat).await.unwrap();
    let old_project = project.clone();
    store.run(move |conn| {
        conn.execute("INSERT INTO literature_summaries(session_id,project,receipt,title,markdown) VALUES(1,?1,?2,'原报告','旧正文')",
            params![old_project,format!("id:{ID}")]).map_err(|e|e.to_string())?;
        Ok(())
    }).await.unwrap();
    let lookup = Lookup {
        project: Some(project.clone()),
        session: 1,
        key: format!("id:{ID}"),
        id: Some(ID.into()),
        question: None,
        answer: None,
    };
    let stored = lookup.document(&store, false).await.unwrap().unwrap();
    assert!(stored.package.is_none());
    let result = present(&projects, Some(&project), stored).await.unwrap();
    assert_eq!(result.markdown, "旧正文");
    assert!(result.path.is_some() && result.evidence_path.is_none() && result.file_error.is_none());
    assert!(!result.has_archived_evidence);
}

#[test]
fn archived_search_batches_keep_failures_and_distinguish_cached_additions() {
    let project = "audit";
    let (_, mut turn) = review(Some(project));
    turn.research_tool.as_mut().unwrap().database_searches = serde_json::from_value(json!([{
        "database":"crossref","label":"Crossref","kind":"topic","status":"succeeded",
        "pages_read":1,"returned":2,"added":2,"omitted_batches":3,
        "batches":[
            {"page":1,"query":"graph <test>","status":"failed","reason":"HTTP 429"},
            {"page":1,"query":"graph <test>","status":"succeeded","returned":2},
            {"page":1,"query":"graph <test>","status":"cached","added":1}
        ]
    }]))
    .unwrap();
    let html = render::render(&turn, 1, &turn.user, Some(project))
        .unwrap()
        .package
        .unwrap();
    assert!(html.contains("graph &lt;test&gt;"));
    assert!(html.contains("HTTP 429"));
    assert!(html.contains("缓存补入 1 条"));
    assert!(html.contains("已省略 3 条"));
}

#[test]
fn archive_preserves_per_database_counts_and_both_providers_of_a_deduplicated_doi() {
    use kagent_core::agent::research_loop::{SearchKind, SearchStatus, SourceProviders};
    let project = "test-project";
    let (_, mut turn) = review(Some(project));
    let tool = turn.research_tool.as_mut().unwrap();
    // The second source is a single DOI returned by both indexes. The first has no audited providers.
    tool.source_providers = vec![SourceProviders {
        id: 2,
        providers: vec!["crossref".into(), "openalex".into()],
    }];
    let crossref = tool.search("crossref", "Crossref", SearchKind::Topic);
    crossref.page(2);
    crossref.added = 2;
    let openalex = tool.search("openalex", "OpenAlex", SearchKind::Topic);
    openalex.page(1);
    let tracing = tool.search("openalex", "OpenAlex", SearchKind::Citations);
    tracing.partial_history = true;
    tracing.page(0);
    tracing.stop(SearchStatus::Failed, "临时中断");
    let doc = render::render(&turn, 1, &turn.user, Some(project)).unwrap();
    let html = doc.package.unwrap();
    let section = |title: &str| {
        html.split_once(&format!("<h2>{title}</h2><pre>"))
            .unwrap_or_else(|| panic!("缺少 {title}"))
            .1
            .split_once("</pre>")
            .unwrap()
            .0
    };
    let first = section("主题检索 · Crossref");
    assert!(first.contains("已完成") && first.contains("已读 1 页 · 返回 2 条 · 去重新增 2 条"));
    assert!(section("主题检索 · OpenAlex").contains("已读 1 页 · 返回 1 条 · 去重新增 0 条"));
    let cited = section("引文追踪 · OpenAlex");
    assert!(
        cited.contains("失败") && cited.contains("临时中断") && cited.contains("统计从恢复检索起")
    );
    assert!(cited.contains("已读 1 页 · 返回 0 条 · 去重新增 0 条"));
    assert!(!section("来源 [1] 研究 A").contains("检索来源"));
    let shared = section("来源 [2] 研究 B");
    assert!(shared.contains(SECOND) && shared.contains("检索来源：crossref、openalex"));
    assert_eq!(html.matches("<h2>来源 [2]").count(), 1);
}

#[tokio::test]
async fn reopens_a_frozen_package_without_rebuilding_its_database_history_or_hash() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().join("data"));
    let project = "saved-project";
    let (chat, _) = review(Some(project));
    let (rev, _) = store.load().await.unwrap();
    store.save(rev, chat).await.unwrap();
    store.run(move |conn| {
        let html = "<main><section><h2>检索记录</h2><pre>收录来源：2</pre></section></main>";
        let digest = crate::projects::evidence_package::package_digest(html);
        let markdown = format!("# 原报告\n\n[离线证据](./evidence-{digest}.html)\n");
        let report_sha256 = format!("{:x}", Sha256::digest(markdown.as_bytes()));
        let key = format!("id:{ID}");
        conn.execute("INSERT INTO literature_summaries(session_id,project,receipt,title,markdown,evidence_package) VALUES(1,?1,?2,'原报告',?3,?4)",
            params![project, key, markdown, html]).map_err(|e| e.to_string())?;
        let archived = archived_evidence(&conn, 1, Some(project), &key, &report_sha256)?.unwrap();
        assert_eq!(archived.html, html);
        assert_eq!(archived.sha256, digest);
        Ok(())
    }).await.unwrap();
}

#[tokio::test]
async fn summary_persists_per_project_and_session_and_restores_missing_files_without_overwriting_edits(
) {
    let directory = tempfile::tempdir().unwrap();
    let app = directory.path().join("data");
    let projects = ProjectStore::new(app.clone());
    let project = projects.test_project(directory.path(), "research");
    let store = ChatStore::new(app.clone());
    let (chat, turn) = review(Some(&project));
    let (rev, _) = store.load().await.unwrap();
    store.save(rev, chat).await.unwrap();
    let lookup = |scope: Option<String>, session| Lookup {
        project: scope,
        session,
        key: format!("id:{ID}"),
        id: Some(ID.into()),
        question: None,
        answer: None,
    };
    assert!(lookup(Some("other".into()), 1)
        .document(&store, false)
        .await
        .unwrap()
        .is_none());
    capture(&store, &projects, Some(&project), None, &turn)
        .await
        .unwrap();
    let reopened = ChatStore::new(app);
    let record = lookup(Some(project.clone()), 1);
    let fetch = || async {
        let doc = record.document(&reopened, false).await.unwrap().unwrap();
        present(&projects, Some(&project), doc).await.unwrap()
    };
    let result = fetch().await;
    assert!(result.has_archived_evidence);
    let path = result.path.unwrap();
    let package = result.evidence_path.unwrap();
    let html = std::fs::read_to_string(&package).unwrap();
    assert!(
        html.contains("Scores improved. Validation cohort.")
            && html.contains("第 7 页")
            && html.contains("已截短")
    );
    assert!(
        html.contains("支持证据 [1]") && html.contains("来源 [1] 适用条件：Validation cohort.")
    );
    assert!(html.contains("来源 [2]") && html.contains("未留存结果原文"));
    std::fs::remove_file(&package).unwrap();
    assert_eq!(
        fetch().await.evidence_path.as_deref(),
        Some(package.as_str())
    );
    assert_eq!(std::fs::read_to_string(&package).unwrap(), html);
    std::fs::write(&package, "user-edited package").unwrap();
    assert!(fetch().await.file_error.is_some());
    assert_eq!(
        std::fs::read_to_string(&package).unwrap(),
        "user-edited package"
    );
    std::fs::write(&package, &html).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), result.markdown);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(fetch().await.path.as_deref(), Some(path.as_str()));
    std::fs::write(&path, b"edited by user").unwrap();
    let conflict = fetch().await;
    assert!(conflict.path.is_none() && conflict.file_error.is_some());
    assert_eq!(conflict.markdown, result.markdown);
    assert_eq!(std::fs::read(&path).unwrap(), b"edited by user");
    assert!(lookup(Some(project.clone()), 2)
        .document(&reopened, false)
        .await
        .is_err());
    let scope = project.clone();
    let digest = result.report_sha256;
    reopened.run(move |conn| {
        let key = format!("id:{ID}");
        let read = |session, project| archived_evidence(&conn, session, Some(project), &key, &digest);
        assert!(read(2, &scope)?.is_none() && read(1, "other project")?.is_none());
        let found = read(1, &scope)?.unwrap();
        assert_eq!(found.html, html);
        assert_eq!(found.sha256, crate::projects::evidence_package::package_digest(&html));
        assert!(archived_evidence(&conn, 1, Some(&scope), &key, "different report").is_err());
        conn.execute("UPDATE literature_summaries SET evidence_package=replace(evidence_package,'Scores improved.', 'Changed.') WHERE session_id=1 AND project=?1 AND receipt=?2", params![scope,key]).map_err(|e| e.to_string())?;
        assert!(read(1, &scope).err().unwrap().contains("证据包与冻结的报告链接不匹配"));
        conn.execute("UPDATE literature_summaries SET evidence_package=NULL WHERE session_id=1 AND project=?1 AND receipt=?2", params![scope,key]).map_err(|e| e.to_string())?;
        assert!(read(1, &scope)?.is_none());
        Ok(())
    }).await.unwrap();
    store.clear().await.unwrap();
    assert!(record.document(&store, false).await.unwrap().is_none());
}

#[test]
fn direct_bibliographies_keep_source_titles_and_do_not_promote_them_to_read_abstracts() {
    let (_, mut turn) = review(None);
    turn.answer=format!("PubMed 文献检索 · 共 17 条匹配，本次显示 1 条\n\n1. A title · 摘要\nPMID 12345 · {FIRST}\n作者：Fixture");
    turn.source_urls = vec![FIRST.into()];
    turn.research_tool.as_mut().unwrap().synthesis_sources = None;
    let (_, rows) = sources::parse(&turn).unwrap();
    assert_eq!(rows[0].title, "A title · 摘要");
    assert_eq!(rows[0].level, "题录");
    assert!(render::render(&turn, 1, &turn.user, None)
        .unwrap()
        .markdown
        .contains("17 条匹配"));
    turn.action = kagent_core::chat::Action::LiteratureSearch;
    turn.answer=format!("Crossref 书目检索 · 1 条结果\n\n1. Another title\nJournal, 2020\nDOI：{SECOND}\n\n检索条件 · 2020");
    turn.source_urls = vec![SECOND.into()];
    let (_, rows) = sources::parse(&turn).unwrap();
    assert_eq!(rows[0].details, "Journal, 2020");
    turn.answer = turn.answer.replace(SECOND, FIRST);
    turn.source_urls = vec![FIRST.into()];
    assert!(sources::parse(&turn).is_none());
}

#[test]
fn failed_synthesis_preserves_grounded_partial_report_and_stopped_runs_do_not_publish() {
    use kagent_core::agent::research_loop::{AgentRun, StopReason};
    let (_, mut turn) = review(None);
    let run = AgentRun {
        iterations: 2,
        max_iterations: 4,
        max_context_sources: None,
        max_search_pages: None,
        tool_calls: 2,
        stop_reason: StopReason::ModelError,
    };
    turn.agent_run = Some(run);
    let summary = render::render(&turn, 1, &turn.user, None).unwrap();
    assert!(summary.markdown.contains("本轮未完成证据综合") && summary.markdown.contains(SECOND));
    assert!(!summary.markdown.contains("研究 A 对照了两种指标"));
    turn.agent_run.as_mut().unwrap().stop_reason = StopReason::UserStopped;
    assert!(render::render(&turn, 1, &turn.user, None).is_none());
}

#[test]
fn local_library_sources_require_their_own_receipted_document_locator() {
    let (_, mut turn) = review(Some("project A"));
    turn.source_urls.clear();
    let tool = turn.research_tool.as_mut().unwrap();
    tool.source_providers[0].providers = vec!["wisp-study".into()];
    turn.answer="科研回答 · WispStudy MCP · 查文献库\n\n该研究比较两种方法 [1]。\n\n来源\n\n[1] 方法评估 · 全文节选\nWispStudy · paper_456 · 第 3 页".into();
    let doc = render::render(&turn, 2, &turn.user, Some("project A")).unwrap();
    assert!(doc.markdown.contains("第 3 页") && !doc.markdown.contains("https://"));
    let mut unbound = turn.clone();
    unbound
        .research_tool
        .as_mut()
        .unwrap()
        .source_providers
        .clear();
    assert!(sources::parse(&unbound).is_none());
    turn.answer = turn.answer.replace("paper_456", "../private");
    assert!(sources::parse(&turn).is_none());
}

#[tokio::test]
async fn scoped_lookups_skip_unrelated_archived_turns_and_only_write_for_backfill() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    let (revision, mut chat) = store.load().await.unwrap();
    let (_, t) = review(Some("A"));
    let binding = json!(["automatic-research", "A", {}, null]).to_string();
    chat.record_pubmed_result(
        Some((ID, binding.clone())),
        &t.user,
        t.answer.clone(),
        t.source_urls.clone(),
        t.research_tool.clone(),
    );
    for _ in 0..20 {
        chat.record_research("later", "unrelated".into());
    }
    let next = "12345678-1234-4123-8123-123456789001";
    chat.record_pubmed_result(
        Some((next, json!([binding, "continue_from", ID]).to_string())),
        "继续检索",
        t.answer,
        t.source_urls,
        t.research_tool,
    );
    store.save(revision, chat).await.unwrap();
    store
        .run(|conn| {
            // A valid JSON row that cannot deserialize as a ChatTurn catches
            // accidental reads of the whole archive without wall-clock limits.
            conn.execute(
                "INSERT INTO desktop_chat_archive(session_id,turn) VALUES(1,'{}')",
                [],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
        .await
        .unwrap();
    let lookup = |project: &str| Lookup {
        project: Some(project.to_owned()),
        session: 1,
        key: format!("id:{ID}"),
        id: Some(ID.into()),
        question: None,
        answer: None,
    };
    assert!(lookup("B").document(&store, false).await.unwrap().is_none());
    let stored = lookup("A").document(&store, false).await.unwrap().unwrap();
    let continuation = Lookup {
        key: format!("id:{next}"),
        id: Some(next.to_owned()),
        ..lookup("A")
    };
    let resumed = continuation.document(&store, false).await.unwrap().unwrap();
    assert_eq!(resumed.title, stored.title);
    assert!(resumed.markdown.contains(&t.user));
    store
        .run(|conn| {
            conn.execute_batch("PRAGMA query_only=ON")
                .map_err(|e| e.to_string())
        })
        .await
        .unwrap();
    assert!(lookup("B").document(&store, false).await.unwrap().is_none());
    let reopened = lookup("A").document(&store, false).await.unwrap().unwrap();
    assert_eq!(reopened.markdown, stored.markdown);
}
