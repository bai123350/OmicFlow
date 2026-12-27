use super::*;

mod predictions;

fn step(ordinal: usize) -> MixedStep {
    MixedStep {
        bibliography: None,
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
        rate: None,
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
            seed: None,
            split_file_sha256: None,
            predictions_sha256: None,
            metrics: BTreeMap::from([
                ("accuracy".into(), definition("correct / total")),
                ("F1".into(), definition("F1 score")),
            ]),
        }),
        issue: None,
        split_evidence: None,
        observed_samples: None,
        prediction_evidence: None,
    }
}

#[test]
fn recorded_seed_is_optional_and_preserves_exact_integer_values() {
    let mut manifest = serde_json::to_value(capture("a").manifest.unwrap()).unwrap();
    assert!(manifest.get("seed").is_none());
    manifest["seed"] = serde_json::json!(i64::MAX);
    assert_eq!(
        serde_json::from_value::<ExperimentManifest>(manifest.clone())
            .unwrap()
            .seed,
        Some(i64::MAX)
    );
    for invalid in [
        serde_json::Value::Null,
        serde_json::json!(true),
        serde_json::json!(1.25),
        serde_json::json!("42"),
    ] {
        manifest["seed"] = invalid;
        assert!(serde_json::from_value::<ExperimentManifest>(manifest.clone()).is_err());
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
fn custom_rate_contracts_distinguish_incompatible_and_legacy_reports() {
    let (steps, metrics, mut captures) = fixture();
    fn spec<'a>(
        captures: &'a mut BTreeMap<String, BoundExperiment>,
        key: &str,
    ) -> &'a mut MetricDefinition {
        captures
            .get_mut(key)
            .unwrap()
            .capture
            .manifest
            .as_mut()
            .unwrap()
            .metrics
            .get_mut("F1")
            .unwrap()
    }
    let rate = RateDefinition {
        numerator: "completed".into(),
        denominator: "enrolled".into(),
        grouping: "site".into(),
        missing: "exclude".into(),
    };
    for key in ["job-2", "job-3"] {
        spec(&mut captures, key).unit = "ratio".into();
    }
    assert_eq!(
        compare(&steps, &metrics, &captures)[1].status,
        ComparisonStatus::Insufficient
    );
    spec(&mut captures, "job-2").rate = Some(rate.clone());
    assert_eq!(
        compare(&steps, &metrics, &captures)[1].status,
        ComparisonStatus::Insufficient
    );
    spec(&mut captures, "job-3").rate = Some(rate.clone());
    let same = compare(&steps, &metrics, &captures);
    assert_eq!(same[1].status, ComparisonStatus::Comparable);
    assert!(render(&same).contains("分母 enrolled"));
    for (key, label) in [
        ("numerator", "分子"),
        ("denominator", "分母"),
        ("grouping", "分组"),
        ("missing", "空值处理"),
    ] {
        let mut changed = serde_json::json!(rate);
        changed[key] = "changed".into();
        spec(&mut captures, "job-3").rate = Some(serde_json::from_value(changed).unwrap());
        let results = compare(&steps, &metrics, &captures);
        assert_eq!(results[0].status, ComparisonStatus::Comparable);
        assert_eq!(results[1].status, ComparisonStatus::Incompatible);
        assert!(results[1].reasons.iter().any(|r| r.contains(label)));
    }
    let mut wire = serde_json::json!(spec(&mut captures, "job-2"));
    for invalid in [
        serde_json::Value::Null,
        serde_json::json!({"grouping":"city"}),
    ] {
        wire["rate"] = invalid;
        assert!(serde_json::from_value::<MetricDefinition>(wire.clone()).is_err());
    }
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
    type InvalidCaptureCase = (&'static str, fn(&mut CapturedExperiment));
    let bad: [InvalidCaptureCase; 7] = [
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

fn add_split_proof(capture: &mut CapturedExperiment, file: &str, members: &str, count: u64) {
    let manifest = capture.manifest.as_mut().unwrap();
    manifest.schema_version = 2;
    manifest.split_file_sha256 = Some(file.to_uppercase().repeat(64));
    capture.split_evidence = Some(SplitEvidence {
        file_sha256: Some(file.repeat(64)),
        membership_sha256: Some(members.repeat(64)),
        sample_count: Some(count),
        issue: None,
    });
}

fn v3_fixture() -> (
    Vec<MixedStep>,
    Vec<String>,
    BTreeMap<String, BoundExperiment>,
) {
    let (steps, metrics, mut captures) = fixture();
    for bound in captures.values_mut() {
        let capture = &mut bound.capture;
        add_split_proof(capture, "c", "a", 4);
        capture.manifest.as_mut().unwrap().schema_version = 3;
        capture.observed_samples = Some(BTreeMap::from([
            (
                "accuracy".into(),
                ObservedSamples {
                    membership_sha256: "A".repeat(64),
                    sample_count: 4,
                },
            ),
            (
                "F1".into(),
                ObservedSamples {
                    membership_sha256: "b".repeat(64),
                    sample_count: 3,
                },
            ),
        ]));
    }
    (steps, metrics, captures)
}

#[test]
fn v3_checks_coverage_against_each_metrics_own_observations_and_split() {
    let (steps, metrics, mut captures) = v3_fixture();
    let results = compare(&steps, &metrics, &captures);
    assert_eq!(
        results[0].observation_verification,
        Some(ObservationVerification::Verified)
    );
    assert_eq!(results[0].status, ComparisonStatus::Comparable);
    assert_eq!(results[1].split_verification, SplitVerification::Verified);
    assert_eq!(
        results[1].observation_verification,
        Some(ObservationVerification::Different)
    );
    assert_eq!(results[1].status, ComparisonStatus::Incompatible);
    assert_eq!(results[1].rows[0].observed_sample_count, Some(3));
    assert!(render(&results).contains("指标样本与划分不同"));
    let b = &mut captures.get_mut("job-3").unwrap().capture;
    b.observed_samples
        .as_mut()
        .unwrap()
        .get_mut("accuracy")
        .unwrap()
        .membership_sha256 = "d".repeat(64);
    let result = compare(&steps, &metrics, &captures).remove(0);
    assert_eq!(
        result.observation_verification,
        Some(ObservationVerification::Different)
    );
    assert_eq!(
        result.rows[1].observed_sample_count,
        result.rows[1].sample_count
    );
    // Both nodes can match their own splits while the cross-node sets differ.
    let b = &mut captures.get_mut("job-3").unwrap().capture;
    b.split_evidence.as_mut().unwrap().membership_sha256 = Some("d".repeat(64));
    let result = compare(&steps, &metrics, &captures).remove(0);
    assert_eq!(
        result.observation_verification,
        Some(ObservationVerification::Verified)
    );
    assert_eq!(result.status, ComparisonStatus::Incompatible);
}

#[test]
fn v3_needs_independent_receipts_and_counts_that_agree_with_statistics() {
    let (steps, metrics, original) = v3_fixture();
    let cases: [fn(&mut BoundExperiment); 6] = [
        |b| b.capture.manifest.as_mut().unwrap().schema_version = 2,
        |b| b.capture.observed_samples = None,
        |b| b.capture.split_evidence = None,
        |b| {
            b.capture
                .observed_samples
                .as_mut()
                .unwrap()
                .get_mut("accuracy")
                .unwrap()
                .sample_count = 3
        },
        |b| b.fingerprint = "1".repeat(64),
        |b| b.capture.metrics_sha256 = "4".repeat(64),
    ];
    for mutate in cases {
        let mut captures = original.clone();
        mutate(captures.get_mut("job-3").unwrap());
        let result = compare(&steps, &metrics, &captures).remove(0);
        assert_eq!(
            result.observation_verification,
            Some(ObservationVerification::Insufficient)
        );
        assert_eq!(result.status, ComparisonStatus::Insufficient);
    }
    let mut interrupted = steps;
    interrupted[1].exit_code = None;
    let result = compare(&interrupted, &metrics, &original).remove(0);
    assert!(result.rows[1].observed_membership_sha256.is_none());
    assert_eq!(result.rows[0].observed_sample_count, Some(4));
    assert!(result
        .reasons
        .iter()
        .any(|reason| reason.contains("缺少与原指标作业匹配的划分文件声明")));
    assert_eq!(
        result.observation_verification,
        Some(ObservationVerification::Insufficient)
    );
}

#[test]
fn v3_sanitizes_optional_observations_without_losing_other_metrics() {
    let (_, _, captures) = v3_fixture();
    let mut wire = serde_json::to_value(&captures["job-2"].capture).unwrap();
    wire["observed_samples"]["private-sample-id"] = wire["observed_samples"]["accuracy"].clone();
    for invalid in [
        serde_json::json!({"membership_sha256":"sensitive", "sample_count":4}),
        serde_json::json!({"membership_sha256":"a".repeat(64), "sample_count":100_001}),
        serde_json::json!({"membership_sha256":"a".repeat(64), "sample_count":0}),
        serde_json::json!({"membership_sha256":"a".repeat(64), "sample_count":3, "sample_id":"private"}),
        serde_json::Value::Null,
    ] {
        wire["observed_samples"]["F1"] = invalid;
        let mut saved: CapturedExperiment = serde_json::from_value(wire.clone()).unwrap();
        saved.sanitize_for_storage();
        let observed = saved.observed_samples.unwrap();
        assert_eq!(
            observed.keys().map(String::as_str).collect::<Vec<_>>(),
            ["accuracy"]
        );
    }
    wire["manifest"]["metrics"]["sample_id"] = wire["manifest"]["metrics"]["accuracy"].clone();
    let mut invalid: CapturedExperiment = serde_json::from_value(wire).unwrap();
    invalid.sanitize_for_storage();
    assert!(invalid.manifest.is_none() && invalid.observed_samples.is_none());
}

#[test]
fn distinct_split_files_can_verify_equal_members_without_changing_numeric_observations() {
    let (steps, metrics, mut captures) = fixture();
    add_split_proof(&mut captures.get_mut("job-2").unwrap().capture, "c", "a", 8);
    add_split_proof(&mut captures.get_mut("job-3").unwrap().capture, "d", "A", 8);
    let results = compare(&steps, &metrics, &captures);
    assert!(results
        .iter()
        .all(|r| r.split_verification == SplitVerification::Verified
            && r.status == ComparisonStatus::Comparable));
    let rows = &results[0].rows;
    assert!(results[0].observation_verification.is_none());
    assert!(!render(&results).contains("指标样本"));
    assert!(serde_json::to_value(&results[0])
        .unwrap()
        .get("observation_verification")
        .is_none());
    assert_eq!(rows[0].sample_count, Some(8));
    assert_eq!(rows[0].stats.unwrap().n, 4);
    assert_ne!(rows[0].split_file_sha256, rows[1].split_file_sha256);
    let report = render(&results);
    assert!(report.contains("划分样本数 8") && report.contains("样本集合一致"));
    assert_eq!(
        serde_json::to_value(&results[0]).unwrap()["split_verification"],
        "verified"
    );

    captures
        .get_mut("job-3")
        .unwrap()
        .capture
        .manifest
        .as_mut()
        .unwrap()
        .split = "validation".into();
    let result = compare(&steps, &metrics, &captures).remove(0);
    assert_eq!(result.split_verification, SplitVerification::Verified);
    assert_eq!(result.status, ComparisonStatus::Incompatible);
    assert!(result.reasons.iter().any(|s| s.contains("数据划分")));
}

#[test]
fn matching_declarations_do_not_make_different_memberships_or_counts_comparable() {
    let (steps, metrics, mut captures) = fixture();
    add_split_proof(&mut captures.get_mut("job-2").unwrap().capture, "c", "a", 8);
    for (hash, count) in [("b", 8), ("a", 9)] {
        add_split_proof(
            &mut captures.get_mut("job-3").unwrap().capture,
            "c",
            hash,
            count,
        );
        let result = compare(&steps, &metrics, &captures).remove(0);
        assert_eq!(result.split_verification, SplitVerification::Different);
        assert_eq!(result.status, ComparisonStatus::Incompatible);
        assert!(result.reasons.iter().any(|s| s.contains("样本集合不同")));
        assert_eq!(result.rows[1].sample_count, Some(count));
        assert_eq!(result.rows[1].dataset, result.rows[0].dataset);
    }
}

#[test]
fn v2_requires_proof_from_each_independent_operation() {
    let (steps, metrics, mut original) = fixture();
    add_split_proof(&mut original.get_mut("job-2").unwrap().capture, "c", "a", 8);
    let cases: [fn(&mut BoundExperiment); 7] = [
        |_| {}, // v1
        |b| b.capture.manifest = None,
        |b| {
            add_split_proof(&mut b.capture, "d", "a", 8);
            b.capture.split_evidence = None;
        },
        |b| {
            add_split_proof(&mut b.capture, "d", "a", 8);
            b.capture.metrics_sha256 = "0".repeat(64);
        },
        |b| {
            add_split_proof(&mut b.capture, "d", "a", 8);
            b.fingerprint = "1".repeat(64);
        },
        |b| {
            add_split_proof(&mut b.capture, "d", "a", 0);
        },
        |b| {
            add_split_proof(&mut b.capture, "d", "a", 100_001);
        },
    ];
    for change in cases {
        let mut captures = original.clone();
        change(captures.get_mut("job-3").unwrap());
        let result = compare(&steps, &metrics, &captures).remove(0);
        assert_eq!(result.split_verification, SplitVerification::Insufficient);
        assert_eq!(result.status, ComparisonStatus::Insufficient);
        assert!(result.rows.iter().all(|row| row.stats.is_some()));
    }
    let mut captures = original.clone();
    captures.remove("job-3");
    assert_eq!(
        compare(&steps, &metrics, &captures)[0].split_verification,
        SplitVerification::Insufficient
    );
    let mut stopped = steps;
    stopped[1].exit_code = Some(1);
    assert_eq!(
        compare(&stopped, &metrics, &original)[0].split_verification,
        SplitVerification::Insufficient
    );
}

#[test]
fn unreadable_or_mismatched_proofs_retain_verified_manifest_and_numeric_summary() {
    let (steps, metrics, mut captures) = fixture();
    add_split_proof(&mut captures.get_mut("job-2").unwrap().capture, "c", "a", 8);
    for issue in [
        None,
        Some("split_missing"),
        Some("split_invalid"),
        Some("split_digest_mismatch"),
        Some("unsafe text"),
    ] {
        let capture = &mut captures.get_mut("job-3").unwrap().capture;
        add_split_proof(capture, "d", "a", 8);
        let proof = capture.split_evidence.as_mut().unwrap();
        proof.file_sha256 = Some("e".repeat(64));
        proof.issue = issue.map(str::to_owned);
        let result = compare(&steps, &metrics, &captures).remove(0);
        let row = &result.rows[1];
        assert_eq!(result.split_verification, SplitVerification::Insufficient);
        assert_eq!(result.status, ComparisonStatus::Insufficient);
        assert_eq!(row.dataset.as_deref(), Some("test-graphs"));
        assert_eq!(row.stats.unwrap().n, 4);
        assert_eq!(row.split_file_sha256, Some("e".repeat(64)));
        assert!(row.membership_sha256.is_none() && row.sample_count.is_none());
        assert!(!result.reasons.iter().any(|r| r.contains("unsafe text")));
        let capture = &mut captures.get_mut("job-3").unwrap().capture;
        capture.sanitize_for_storage();
        let proof = capture.split_evidence.as_ref().unwrap();
        assert!(proof.sample_count.is_none() && proof.membership_sha256.is_none());
        assert!(capture.issue.is_none() && capture.manifest.is_some());
    }
}

#[test]
fn old_artifacts_roundtrip_and_new_optional_proof_cannot_break_the_metrics_record() {
    let (steps, metrics, captures) = fixture();
    let result = compare(&steps, &metrics, &captures).remove(0);
    assert_eq!(
        result.split_verification,
        SplitVerification::DeclarationOnly
    );
    let old = capture("a");
    let mut wire = serde_json::to_value(&old).unwrap();
    assert!(
        wire.get("split_evidence").is_none() && wire["manifest"].get("split_file_sha256").is_none()
    );
    assert_eq!(
        serde_json::from_value::<CapturedExperiment>(wire.clone()).unwrap(),
        old
    );
    for value in [serde_json::Value::Null, "a".repeat(64).into()] {
        wire["manifest"]["split_file_sha256"] = value;
        assert!(serde_json::from_value::<CapturedExperiment>(wire.clone())
            .unwrap()
            .checked_manifest()
            .is_err());
    }
    wire["manifest"]["schema_version"] = 2.into();
    for value in [
        serde_json::Value::Null,
        "g".repeat(64).into(),
        "a".repeat(63).into(),
    ] {
        wire["manifest"]["split_file_sha256"] = value;
        assert!(serde_json::from_value::<CapturedExperiment>(wire.clone())
            .unwrap()
            .checked_manifest()
            .is_err());
    }
    wire["manifest"]
        .as_object_mut()
        .unwrap()
        .remove("split_file_sha256");
    assert!(serde_json::from_value::<CapturedExperiment>(wire.clone())
        .unwrap()
        .checked_manifest()
        .is_err());
    wire["manifest"]["split_file_sha256"] = "c".repeat(64).into();
    for invalid in [
        serde_json::json!(42),
        serde_json::json!({"unexpected": "unknown field"}),
        serde_json::json!({"file_sha256":"c".repeat(64), "membership_sha256":"private value", "sample_count":3}),
        serde_json::json!({"file_sha256":"c".repeat(64), "membership_sha256":"a".repeat(64), "sample_count":100_001}),
    ] {
        wire["split_evidence"] = invalid;
        let saved = serde_json::from_value::<CapturedExperiment>(wire.clone()).unwrap();
        assert!(saved.checked_manifest().is_ok());
        let proof = saved.split_evidence.unwrap();
        assert_eq!(proof.issue.as_deref(), Some("split_invalid"));
        assert!(proof.sample_count.is_none() && proof.membership_sha256.is_none());
    }
}
