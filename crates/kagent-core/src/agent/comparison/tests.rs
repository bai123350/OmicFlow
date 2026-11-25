use super::*;

fn step(ordinal: usize) -> MixedStep {
    MixedStep {
        ordinal,
        kind: "metrics".into(),
        state: "succeeded".into(),
        host: format!("node-{ordinal}"),
        helper: "remote/kagent_tmux.py".into(),
        workdir: format!("/experiment/{ordinal}"),
        reason: String::new(),
        evidence: "[stdout] metrics.csv · 4 行数据\naccuracy: n=4, mean=0.85, min=0.7, max=1\nF1: n=3, mean=0.6, min=0.4, max=0.8".into(),
        operation: Some(format!("job-{ordinal}")),
        dependencies: Vec::new(),
        exit_code: Some(0),
    }
}

fn capture(hash_character: &str) -> CapturedExperiment {
    let definition = |name: &str| MetricDefinition {
        definition: name.into(),
        unit: "fraction".into(),
        aggregation: "macro".into(),
    };
    let metrics_sha256 = hash_character.repeat(64);
    CapturedExperiment {
        metrics_sha256: metrics_sha256.clone(),
        manifest_sha256: Some("3".repeat(64)),
        manifest: Some(ExperimentManifest {
            schema_version: 1,
            metrics_sha256,
            dataset: "test-graphs".into(),
            dataset_version: "v2".into(),
            split: "test".into(),
            metrics: BTreeMap::from([
                ("accuracy".into(), definition("correct / total")),
                ("F1".into(), definition("F1 score")),
            ]),
        }),
        issue: None,
    }
}

fn fixture() -> (
    Vec<MixedStep>,
    Vec<String>,
    BTreeMap<String, BoundExperiment>,
) {
    (
        vec![step(2), step(3)],
        vec!["accuracy".into(), "F1".into()],
        BTreeMap::from([
            (
                "job-2".into(),
                BoundExperiment {
                    fingerprint: "1".repeat(64),
                    capture: capture("a"),
                },
            ),
            (
                "job-3".into(),
                BoundExperiment {
                    fingerprint: "2".repeat(64),
                    capture: capture("b"),
                },
            ),
        ]),
    )
}

#[test]
fn compares_only_bound_numeric_observations_and_preserves_source_order() {
    let (mut steps, metrics, captures) = fixture();
    steps[0].evidence = steps[0].evidence.replace("0.85", "0.75");
    let results = compare(&steps, &metrics, &captures);
    assert_eq!(results.len(), 2);
    assert!(results
        .iter()
        .all(|r| r.status == ComparisonStatus::Comparable));
    assert_eq!(
        results[0].rows[0].stats.unwrap(),
        MetricStats {
            n: 4,
            mean: 0.75,
            min: 0.7,
            max: 1.0
        }
    );
    assert_eq!(results[0].rows[1].stats.unwrap().mean, 0.85);
    assert_eq!(results[1].rows[0].stats.unwrap().n, 3);
    assert_ne!(
        results[0].rows[0].metrics_sha256,
        results[0].rows[1].metrics_sha256
    );
    let report = render(&results);
    assert!(report.contains("步骤 2 · node-2 · /experiment/2/metrics.csv · 操作 job-2"));
    assert!(report.contains("accuracy · n=4，均值 0.75") && report.contains("单位 fraction"));
    assert!(report.contains("metrics.csv SHA-256") && report.contains("experiment.json SHA-256"));
}

#[test]
fn scientific_contexts_must_match_exactly_and_are_scoped_to_each_column() {
    let (steps, metrics, captures) = fixture();
    let mismatches: [(_, fn(&mut ExperimentManifest)); 6] = [
        ("数据集", |m| m.dataset = "other".into()),
        ("数据集版本", |m| m.dataset_version = "v3".into()),
        ("数据划分", |m| m.split = "validation".into()),
        ("指标定义", |m| {
            m.metrics.get_mut("F1").unwrap().definition = "top-k".into()
        }),
        ("指标单位", |m| {
            m.metrics.get_mut("F1").unwrap().unit = "percent".into()
        }),
        ("汇总方式", |m| {
            m.metrics.get_mut("F1").unwrap().aggregation = "micro".into()
        }),
    ];
    for (name, change) in mismatches {
        let mut captures = captures.clone();
        change(
            captures
                .get_mut("job-3")
                .unwrap()
                .capture
                .manifest
                .as_mut()
                .unwrap(),
        );
        let results = compare(&steps, &metrics, &captures);
        assert_eq!(results[1].status, ComparisonStatus::Incompatible);
        assert!(results[1].reasons.iter().any(|r| r.contains(name)));
        assert!(results[1].rows.iter().all(|r| r.stats.is_some()));
        if name.starts_with("指标") || name == "汇总方式" {
            assert_eq!(results[0].status, ComparisonStatus::Comparable);
        }
    }
}

#[test]
fn stale_missing_and_invalid_metadata_preserve_original_observations() {
    let (steps, metrics, original) = fixture();
    let bad: [(&str, fn(&mut CapturedExperiment)); 7] = [
        ("metrics_sha256", |c| {
            c.manifest.as_mut().unwrap().metrics_sha256 = "c".repeat(64)
        }),
        ("摘要", |c| c.manifest_sha256 = None),
        ("experiment.json", |c| c.manifest = None),
        ("读取失败", |c| c.issue = Some("读取失败".into())),
        ("schema_version", |c| {
            c.manifest.as_mut().unwrap().schema_version = 7
        }),
        ("数据集", |c| {
            c.manifest.as_mut().unwrap().dataset_version.clear()
        }),
        ("单位", |c| {
            c.manifest
                .as_mut()
                .unwrap()
                .metrics
                .get_mut("F1")
                .unwrap()
                .unit = "\n".into()
        }),
    ];
    for (reason, change) in bad {
        let mut captures = original.clone();
        change(&mut captures.get_mut("job-2").unwrap().capture);
        let results = compare(&steps, &metrics, &captures);
        assert_eq!(results[0].status, ComparisonStatus::Insufficient);
        assert!(
            results[0].reasons.iter().any(|s| s.contains(reason)),
            "{reason}"
        );
        assert!(results[0].rows[0].stats.is_some());
        assert!(results[0].rows[0].unit.is_none());
    }
    let mut missing = original;
    let wrong = missing.remove("job-3").unwrap();
    missing.insert("another-operation-on-node-3".into(), wrong);
    let results = compare(&steps, &metrics, &missing);
    assert_eq!(results[0].status, ComparisonStatus::Insufficient);
    assert!(results[0].rows[1].metrics_sha256.is_none());
}

#[test]
fn different_aliases_of_one_directory_cannot_prove_independent_observations() {
    let (steps, metrics, mut captures) = fixture();
    captures.get_mut("job-3").unwrap().fingerprint = "1".repeat(64);
    let compared = compare(&steps, &metrics, &captures);
    assert!(compared
        .iter()
        .all(|comparison| comparison.status == ComparisonStatus::Insufficient));
    assert!(compared[0]
        .reasons
        .iter()
        .any(|why| why.contains("同一实验目录")));
    assert!(compared[0].rows.iter().all(|row| row.stats.is_some()));
    assert_ne!(
        compared[0].rows[0].metrics_sha256,
        compared[0].rows[1].metrics_sha256
    );
}

#[test]
fn different_directories_can_have_identical_csv_bytes() {
    let (steps, metrics, mut captures) = fixture();
    captures.get_mut("job-3").unwrap().capture = capture("a");
    assert_eq!(
        compare(&steps, &metrics, &captures)[0].status,
        ComparisonStatus::Comparable
    );
}

#[test]
fn missing_receipts_columns_and_duplicate_bindings_block_comparison() {
    let (steps, metrics, captures) = fixture();
    let mut missing = steps.clone();
    missing[1].evidence = missing[1].evidence.lines().next().unwrap().to_owned()
        + "\nF1: n=1, mean=0.8, min=0.8, max=0.8";
    let results = compare(&missing, &metrics, &captures);
    assert_eq!(results[0].status, ComparisonStatus::Insufficient);
    assert_eq!(results[1].status, ComparisonStatus::Comparable);
    let mut stopped = steps.clone();
    stopped[1].exit_code = Some(143);
    let results = compare(&stopped, &metrics, &captures);
    assert!(results[0].rows[1].stats.is_none() && results[0].rows[1].unit.is_none());
    for duplicate in [
        vec![steps[0].clone(), steps[0].clone()],
        vec![steps[0].clone()],
    ] {
        assert_eq!(
            compare(&duplicate, &metrics, &captures)[0].status,
            ComparisonStatus::Insufficient
        );
    }
    assert!(compare(&steps, &[], &captures).is_empty());
    assert!(render(&[]).contains("未指定"));
}
