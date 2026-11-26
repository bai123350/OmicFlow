use super::*;

fn v4_fixture() -> (
    Vec<MixedStep>,
    Vec<String>,
    BTreeMap<String, BoundExperiment>,
) {
    let (mut steps, metrics, mut captures) = v3_fixture();
    for step in &mut steps {
        step.evidence = step
            .evidence
            .replace("mean=0.85, min=0.7", "mean=0.75, min=0");
    }
    for bound in captures.values_mut() {
        let manifest = bound.capture.manifest.as_mut().unwrap();
        manifest.schema_version = 4;
        manifest.predictions_sha256 = Some("D".repeat(64));
        bound.capture.prediction_evidence = Some(PredictionEvidence {
            file_sha256: Some("d".repeat(64)),
            checked_count: Some(4),
            mismatch_count: Some(0),
            issue: None,
        });
    }
    (steps, metrics, captures)
}

#[test]
fn predictions_recompute_only_accuracy_and_preserve_prior_reports() {
    let (steps, metrics, mut captures) = v4_fixture();
    let results = compare(&steps, &metrics, &captures);
    assert_eq!(
        results[0].observation_verification,
        Some(ObservationVerification::Verified)
    );
    assert_eq!(
        results[0].prediction_verification,
        Some(PredictionVerification::Verified)
    );
    assert_eq!(results[0].status, ComparisonStatus::Comparable);
    assert_eq!(results[0].rows[0].prediction_checked_count, Some(4));
    assert!(results[1].prediction_verification.is_none());
    assert!(results[1].rows[0].predictions_file_sha256.is_none());
    let capture = &mut captures.get_mut("job-3").unwrap().capture;
    capture.prediction_evidence.as_mut().unwrap().mismatch_count = Some(2);
    let result = compare(&steps, &metrics, &captures).remove(0);
    assert_eq!(
        result.prediction_verification,
        Some(PredictionVerification::Different)
    );
    assert_eq!(result.status, ComparisonStatus::Incompatible);
    assert_eq!(result.rows[1].prediction_mismatch_count, Some(2));
    assert!(render(&[result]).contains("预测与准确率逐样本不同"));
    for bound in captures.values_mut() {
        let m = bound.capture.manifest.as_mut().unwrap();
        m.schema_version = 3;
        m.predictions_sha256 = None;
        bound.capture.sanitize_for_storage();
        assert!(bound.capture.prediction_evidence.is_none());
    }
    let results = compare(&steps, &metrics, &captures);
    assert!(results.iter().all(|r| r.prediction_verification.is_none()));
    assert!(!render(&results).contains("预测"));
    assert!(!serde_json::to_string(&results)
        .unwrap()
        .contains("prediction"));
}

#[test]
fn v4_needs_bound_receipts_matching_digests_and_valid_observation_counts() {
    let (steps, metrics, original) = v4_fixture();
    let cases: [fn(&mut BoundExperiment); 8] = [
        |b| b.capture.prediction_evidence = None,
        |b| b.capture.prediction_evidence.as_mut().unwrap().file_sha256 = Some("2".repeat(64)),
        |b| {
            b.capture
                .prediction_evidence
                .as_mut()
                .unwrap()
                .checked_count = Some(3)
        },
        |b| {
            b.capture
                .prediction_evidence
                .as_mut()
                .unwrap()
                .mismatch_count = Some(5)
        },
        |b| b.capture.observed_samples = None,
        |b| b.capture.metrics_sha256 = "c".repeat(64),
        |b| b.fingerprint = "1".repeat(64),
        |b| {
            let m = b.capture.manifest.as_mut().unwrap();
            m.schema_version = 3;
            m.predictions_sha256 = None;
        },
    ];
    for mutate in cases {
        let mut captures = original.clone();
        mutate(captures.get_mut("job-3").unwrap());
        let result = compare(&steps, &metrics, &captures).remove(0);
        assert_eq!(
            result.prediction_verification,
            Some(PredictionVerification::Insufficient)
        );
        assert_eq!(result.status, ComparisonStatus::Insufficient);
        assert_eq!(result.rows[0].prediction_checked_count, Some(4));
    }
    let mut stopped = steps;
    stopped[1].exit_code = Some(1);
    let result = compare(&stopped, &metrics, &original).remove(0);
    assert!(result.rows[1].predictions_file_sha256.is_none());
    assert_eq!(
        result.prediction_verification,
        Some(PredictionVerification::Insufficient)
    );
}

#[test]
fn prediction_wire_sanitization_preserves_other_metrics_and_excludes_raw_labels() {
    let (_, _, captures) = v4_fixture();
    let mut wire = serde_json::to_value(&captures["job-2"].capture).unwrap();
    for issue in [
        "predictions_missing",
        "predictions_invalid",
        "predictions_samples_mismatch",
        "predictions_digest_mismatch",
        "accuracy_invalid",
        "private label",
    ] {
        wire["prediction_evidence"]["issue"] = issue.into();
        let mut capture: CapturedExperiment = serde_json::from_value(wire.clone()).unwrap();
        capture.sanitize_for_storage();
        assert!(capture.checked_manifest().is_ok() && capture.observed_samples.is_some());
        let proof = capture.prediction_evidence.unwrap();
        assert_eq!(
            proof.issue.as_deref(),
            Some(if issue == "private label" {
                "predictions_invalid"
            } else {
                issue
            })
        );
        assert!(proof.checked_count.is_none() && proof.mismatch_count.is_none());
    }
    for bad in [
        serde_json::json!(42),
        serde_json::json!({"file_sha256":"private label","checked_count":4,"mismatch_count":1}),
        serde_json::json!({"file_sha256":"d".repeat(64),"checked_count":100001,"mismatch_count":0}),
        serde_json::json!({"file_sha256":"d".repeat(64),"checked_count":1,"mismatch_count":0,"label":"private label"}),
    ] {
        wire["prediction_evidence"] = bad;
        let capture: CapturedExperiment = serde_json::from_value(wire.clone()).unwrap();
        let serialized = serde_json::to_string(&capture).unwrap();
        assert!(!serialized.contains("private label"));
        assert!(capture.checked_manifest().is_ok());
        let proof = capture.prediction_evidence.unwrap();
        assert_eq!(proof.issue.as_deref(), Some("predictions_invalid"));
        assert!(proof.mismatch_count.is_none() && proof.checked_count.is_none());
    }
}

#[test]
fn predictions_require_an_accuracy_summary_possible_for_binary_observations() {
    let (steps, metrics, mut captures) = v4_fixture();
    let cases = [
        (2, "0.3", 0, 1, false),
        (1, "0", 0, 1, false),
        (4, "1", 0, 1, false),
        (1, "0", 0, 0, true),
        (1, "1", 1, 1, true),
        (3, "0.666666666667", 0, 1, true),
        (100000, "0.99999", 0, 1, true),
    ];
    for (n, mean, min, max, feasible) in cases {
        let mut steps = steps.clone();
        for step in &mut steps {
            step.evidence = format!(
                "metrics.csv · {n} 行数据\naccuracy: n={n}, mean={mean}, min={min}, max={max}"
            );
        }
        for bound in captures.values_mut() {
            let capture = &mut bound.capture;
            capture
                .observed_samples
                .as_mut()
                .unwrap()
                .get_mut("accuracy")
                .unwrap()
                .sample_count = n;
            capture.prediction_evidence.as_mut().unwrap().checked_count = Some(n);
            capture.split_evidence.as_mut().unwrap().sample_count = Some(n);
        }
        let result = compare(&steps, &metrics, &captures).remove(0);
        let expected = if feasible {
            PredictionVerification::Verified
        } else {
            PredictionVerification::Insufficient
        };
        assert_eq!(
            result.prediction_verification,
            Some(expected),
            "{n} x {mean}"
        );
    }
}

#[test]
fn only_v4_accepts_a_prediction_digest_and_requires_accuracy_as_a_fraction() {
    let (_, _, captures) = v4_fixture();
    let original = serde_json::to_value(&captures["job-2"].capture).unwrap();
    for version in [1, 2, 3] {
        for digest in [serde_json::Value::Null, "a".repeat(64).into()] {
            let mut wire = original.clone();
            let manifest = &mut wire["manifest"];
            manifest["schema_version"] = version.into();
            if version == 1 {
                manifest
                    .as_object_mut()
                    .unwrap()
                    .remove("split_file_sha256");
            }
            manifest["predictions_sha256"] = digest;
            let capture = serde_json::from_value::<CapturedExperiment>(wire).unwrap();
            assert!(capture.checked_manifest().is_err());
        }
    }
    let cases: [fn(&mut serde_json::Value); 6] = [
        |m: &mut serde_json::Value| {
            m.as_object_mut().unwrap().remove("predictions_sha256");
        },
        |m: &mut serde_json::Value| m["predictions_sha256"] = serde_json::Value::Null,
        |m: &mut serde_json::Value| m["predictions_sha256"] = "hash".into(),
        |m: &mut serde_json::Value| {
            m["metrics"].as_object_mut().unwrap().remove("accuracy");
        },
        |m: &mut serde_json::Value| m["metrics"]["accuracy"]["unit"] = "percent".into(),
        |m: &mut serde_json::Value| m["metrics"]["sample_id"] = m["metrics"]["accuracy"].clone(),
    ];
    for mutate in cases {
        let mut wire = original.clone();
        mutate(&mut wire["manifest"]);
        let mut capture = serde_json::from_value::<CapturedExperiment>(wire).unwrap();
        capture.sanitize_for_storage();
        assert!(capture.manifest.is_none() && capture.prediction_evidence.is_none());
    }
}
