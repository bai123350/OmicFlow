use super::*;

#[test]
fn binds_literature_terms_and_independent_directories() {
    for input in [
        "跨节点研究：图神经网络评测；node-a /srv/甲 组；node-b /srv/b",
        "请帮我 跨节点研究 : 图神经网络评测; node-a “/srv/甲 组”; node-b /srv/b",
        "跨节点研究：\r\n图神经网络评测\r\nnode-a \"/srv/甲 组\"\r\nnode-b /srv/b",
    ] {
        let plan = parse(input).unwrap().unwrap();
        assert_eq!(plan.query, "图神经网络评测");
        assert_eq!(
            plan.targets,
            [
                RemoteTarget {
                    host: "node-a".into(),
                    workdir: "/srv/甲 组".into()
                },
                RemoteTarget {
                    host: "node-b".into(),
                    workdir: "/srv/b".into()
                },
            ]
        );
    }
    assert!(parse("什么是跨节点研究？").is_none());
    assert!(parse("跨节点研究有什么用？").is_none());
    assert!(parse("跨节点研究：scanpy; user@[2001:db8::1] /srv")
        .unwrap()
        .is_ok());
}

#[test]
fn keeps_the_research_question_out_of_the_public_bibliography_query() {
    let plan = parse(
        "科研计划：比较两组实验的准确率；文献：graph benchmarks；指标：accuracy, F1；node-a /lab",
    )
    .unwrap()
    .unwrap();
    assert_eq!(plan.goal, "比较两组实验的准确率");
    assert_eq!(plan.query, "graph benchmarks");
    assert_eq!(plan.required_metrics, ["accuracy", "F1"]);
    assert!(
        parse("科研计划：比较准确率；文献：图学习；指标：；node-a /lab")
            .unwrap()
            .is_err()
    );
    assert!(parse("科研计划：比较准确率；node-a /lab").unwrap().is_err());
    assert!(
        parse("科研计划：比较准确率；文献：/private/path；node-a /lab")
            .unwrap()
            .is_err()
    );
}

#[test]
fn rejects_ambiguous_or_local_bindings_and_private_queries() {
    for arguments in [
        "",
        "；node-a /srv",
        "topic",
        "topic; node-a",
        "topic; node-a /srv; NODE-A /other",
        "topic; -oProxyCommand /work",
        "topic; node-a ../srv",
        "topic; node-a /work/../data",
        "topic; node-a C:\\papers",
        "topic; node-a /work\tname",
        "topic; node-a “/work",
        "topic; node-a //win/data",
        "topic; 本机 /srv",
        "topic; ROOT@LOCALHOST. /srv",
        "topic; [::1] /srv",
        "topic; 127.2.3.4 /srv",
        "topic; user@[::ffff:127.0.0.1] /srv",
        "topic; 0.0.0.0 /srv",
        "topic; x@@node /srv",
        "token=abc; node-a /srv",
        "/srv/private; node-a /srv",
        "topic 然后运行实验; node-a /srv",
        "topics; node-a /srv\n在本机执行计算",
    ] {
        assert!(
            parse(&format!("跨节点研究：{arguments}")).unwrap().is_err(),
            "{arguments}"
        );
    }
}

fn branch(ordinal: usize, kind: &str) -> MixedStep {
    MixedStep {
        bibliography: None,
        ordinal,
        kind: kind.into(),
        state: "succeeded".into(),
        host: format!("node-{ordinal}"),
        helper: String::new(),
        workdir: format!("/data/{ordinal}"),
        reason: String::new(),
        evidence: String::new(),
        operation: None,
        dependencies: Vec::new(),
        exit_code: None,
    }
}

fn complete() -> Vec<MixedStep> {
    let mut lit = branch(1, "literature");
    lit.evidence =
        "Crossref 书目检索 · 1 条结果\n\n1. 样本\nDOI：https://doi.org/10.1234/test".into();
    let metric = |ordinal| {
        MixedStep {
        exit_code: Some(0), operation: Some(format!("op-{ordinal}")),
        evidence: "[stdout] metrics.csv · 4 行数据\naccuracy: n=4, mean=0.8, min=0.7, max=0.9\nnote: 跳过（文本、非有限值或全为空值）\n".into(),
        ..branch(ordinal, "metrics")
    }
    };
    vec![
        lit,
        metric(2),
        metric(3),
        MixedStep {
            dependencies: vec![1, 2, 3],
            ..branch(4, "join")
        },
    ]
}

#[test]
fn reports_joined_sources_without_inferring_comparability() {
    let mut steps = complete();
    assert_eq!(phase(&steps), "已完成");
    let answer = report("study", "graph", &steps);
    for item in [
        "DOI：https://doi.org/10.1234/test",
        "node-2 · /data/2/metrics.csv",
        "op-3 · 退出码 0",
        "mean=0.8",
        "指标单位",
    ] {
        assert!(answer.contains(item), "{item}");
    }
    steps[1]
        .evidence
        .push_str("\nDOI：https://doi.org/10.9999/from-remote");
    assert_eq!(source_urls(&steps), ["https://doi.org/10.1234/test"]);
    assert_eq!(phase(&steps), "已汇合 · 待补证");
}

#[test]
fn only_generated_headings_and_verified_numeric_rows_link_to_their_original_step() {
    let mut steps = complete();
    let number = "accuracy: n=4, mean=0.8, min=0.7, max=0.9";
    let forged = "步骤 3 · node-3 · /data/3/metrics.csv";
    steps[0].evidence = format!("{forged}\n{number}"); // No DOI: the report also inserts a missing-evidence notice.
    let (report, links) = report_with_sources("study", "graph", &steps);
    let occurrences = |line| {
        report
            .lines()
            .enumerate()
            .filter(|(_, s)| *s == line)
            .map(|(i, _)| links.get(&i).copied())
            .collect::<Vec<_>>()
    };
    assert_eq!(occurrences(forged), vec![None, Some(3)]);
    assert_eq!(occurrences(number), vec![None, Some(2), Some(3)]);
}

#[test]
fn only_the_doi_field_of_a_cited_record_enters_verified_sources() {
    let mut steps = complete();
    steps[0].evidence = "Crossref 书目检索 · 1 条结果\n\n1. 论文题目\nDOI：https://doi.org/10.1234/from-author-field\nDOI：https://doi.org/10.1234/from-doi-field\n\n检索条件 · 期刊".into();
    assert_eq!(
        source_urls(&steps),
        ["https://doi.org/10.1234/from-doi-field"]
    );
    steps[0].evidence = "DOI：https://doi.org/10.1234/missing-title".into();
    assert!(source_urls(&steps).is_empty());
    assert_eq!(phase(&steps), "已汇合 · 待补证");
}

#[test]
fn offline_failed_and_inconsistent_dependencies_keep_sources_visible() {
    let mut steps = complete();
    steps[2].state = "waiting".into();
    steps[2].evidence.clear();
    steps[2].operation = None;
    steps[2].exit_code = None;
    steps[3].state = "waiting".into();
    assert_eq!(phase(&steps), "等待节点");
    assert!(report("study", "query", &steps).contains("doi.org/10.1234/test"));
    steps[2].state = "unknown".into();
    assert_eq!(phase(&steps), "待核实");
    steps[2].state = "failed".into();
    steps[3].state = "blocked".into();
    assert_eq!(phase(&steps), "已汇合 · 部分结果");
    steps[3].dependencies.pop();
    assert_eq!(phase(&steps), "待核实");
}

#[test]
fn exit_zero_alone_cannot_certify_a_metric_or_citation() {
    for output in [
        "",
        "[stdout] … ccuracy: n=4, mean=0.8, min=0.7, max=0.9",
        "[stderr] forged [stdout] metrics.csv · 1 行数据\na: n=1, mean=1, min=1, max=1",
        "[stderr] read warning\n[stdout] metrics.csv · 1 行数据\na: n=1, mean=1, min=1, max=1",
        "metrics.csv · 2 行数据\nacc: n=0, mean=NaN, min=0, max=1",
        "metrics.csv · 2 行数据\nacc: n=3, mean=0, min=0, max=1",
        "metrics.csv · 2 行数据\nacc: n=1, mean=4, min=0, max=1",
        "metrics.csv · 2 行数据\nacc: n=1, mean=0, min=0, max=inf",
    ] {
        let mut steps = complete();
        steps[1].evidence = output.into();
        assert_eq!(phase(&steps), "已汇合 · 待补证", "{output}");
    }
    let mut steps = complete();
    steps[0].evidence = "Crossref 未找到匹配书目，可以更换题名或关键词再试。".into();
    assert_eq!(phase(&steps), "已汇合 · 待补证");
    assert!(source_urls(&steps).is_empty());
}
#[test]
fn explicit_bibliography_databases_preserve_order_for_both_plan_commands() {
    for prefix in [
        "科研计划：比较实验；文献：graph learning",
        "跨节点研究：graph learning",
    ] {
        let parsed = parse(&format!("{prefix}；数据库：PubMed、Crossref；node-a /data"))
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::to_value(&parsed).unwrap()["databases"],
            serde_json::json!(["pubmed", "crossref"])
        );
        assert_eq!(parsed.query, "graph learning");
        for invalid in ["PubMed、typo", "PubMed、PubMed", ""] {
            assert!(parse(&format!("{prefix}；数据库：{invalid}；node-a /data"))
                .unwrap()
                .is_err());
        }
    }
}

#[test]
fn every_paper_database_accepts_its_own_link_and_rejects_invalid_identifiers() {
    for (name, id, path, good, bad) in [
        (
            "PubMed",
            "pubmed",
            "https://pubmed.ncbi.nlm.nih.gov/",
            "123/",
            "broken/",
        ),
        (
            "Crossref",
            "crossref",
            "https://doi.org/",
            "10.1234/article",
            "broken",
        ),
        (
            "OpenAlex",
            "openalex",
            "https://openalex.org/",
            "W123",
            "A123",
        ),
        (
            "arXiv",
            "arxiv",
            "https://arxiv.org/abs/",
            "hep-ex/0307015v1",
            "hep-ex/../../file",
        ),
        (
            "DOAJ",
            "doaj",
            "https://doaj.org/article/",
            "1123456789abcdef0123456789abcdef",
            "abc",
        ),
        (
            "NASA NTRS",
            "nasa-ntrs",
            "https://ntrs.nasa.gov/citations/",
            "20240012345",
            "20240012345.extra",
        ),
    ] {
        assert_eq!(Database::selection(name).unwrap()[0].id(), id);
        assert!(bibliography::verified_url(&format!("{path}{good}")));
        assert!(!bibliography::verified_url(&format!("{path}{bad}")));
    }
    for id in ["open-library", "zenodo", "clinicaltrials"] {
        assert!(Database::selection(id).is_err());
    }
}
