use super::*;
use crate::dispatch::Target;

#[test]
fn all_steps_inherit_the_exact_scope_and_workdir() {
    for (question, target, path) in [
        (
            "在 /srv/project 先执行目录巡检，再检查磁盘用量",
            Target::Auto,
            "/srv/project",
        ),
        (
            "请在 node-a 的 /srv 下先执行目录巡检，然后查看磁盘空间。",
            Target::Host("node-a".into()),
            "/srv",
        ),
        (
            "在 node-b、node-a 的 “/项目 再分类/然后，归档” 中先执行目录巡检,再检查磁盘用量",
            Target::Hosts(vec!["node-b".into(), "node-a".into()]),
            "/项目 再分类/然后，归档",
        ),
        (
            "在所有服务器的 /data 执行目录巡检再查看磁盘空间",
            Target::All,
            "/data",
        ),
        (
            "在它的 /data 先巡检目录，再查看磁盘空间",
            Target::Focused,
            "/data",
        ),
    ] {
        let plan = parse_workflow(question).unwrap().unwrap();
        assert_eq!(plan.steps.len(), 2);
        for (job, kind) in plan.steps.iter().zip([JobKind::Directory, JobKind::Disk]) {
            assert_eq!(job.kind, kind);
            assert_eq!(job.workdir, path);
            assert_eq!(job.target, target);
        }
    }
    let repeated = parse_workflow("在 /data 先查看磁盘用量，再执行目录巡检，然后查看磁盘空间")
        .unwrap()
        .unwrap();
    assert_eq!(
        repeated.steps.iter().map(|s| s.kind).collect::<Vec<_>>(),
        [JobKind::Disk, JobKind::Directory, JobKind::Disk]
    );
}

#[test]
fn old_single_job_and_chat_inputs_remain_compatible() {
    for text in [
        "请检查 /srv 的磁盘用量",
        "在所有服务器的/data执行目录巡检",
        "请在 node-02 上检查 “/数据/再试” 的磁盘用量",
        "哪台服务器的内存最多？",
        "目录巡检的原理是什么？",
    ] {
        let job = parse_request(text).unwrap();
        assert_eq!(
            parse_workflow(text).unwrap(),
            job.map(|j| WorkflowPlan { steps: vec![j] })
        );
    }
}

#[test]
fn research_workflow_routes_to_the_full_requested_scope() {
    for (scope, target) in [
        ("", Target::Auto),
        ("gpu-01 的 ", Target::Host("gpu-01".into())),
        ("所有服务器的 ", Target::All),
    ] {
        let question = format!("在 {scope}/srv/experiment 先盘点实验文件，再汇总实验指标");
        let steps = parse_workflow(&question).unwrap().unwrap().steps;
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].kind, JobKind::Directory);
        assert_eq!(
            serde_json::to_value(steps[1].kind).unwrap(),
            "metrics_summary"
        );
        assert!(steps
            .iter()
            .all(|s| s.target == target && s.workdir == "/srv/experiment"));
    }
    for invalid in [
        "不要在 /srv/experiment 汇总实验指标",
        "在 /srv/experiment 汇总实验指标，然后训练模型",
        "在 /srv/experiment 先分析 RNA 数据，再汇总实验指标",
        "在 /srv/experiment 只汇总实验指标中 A 组的数据",
        "在 /srv/experiment 盘点实验文件并运行仿真",
        "在 /srv/experiment 训练分类模型",
        "在 /srv/experiment 分析实验结果",
        "汇总实验指标",
    ] {
        assert!(parse_workflow(invalid).is_err(), "{invalid}");
    }
    assert_eq!(parse_workflow("汇总实验指标的原理是什么？").unwrap(), None);
}

#[test]
fn no_negation_condition_path_change_or_unsupported_suffix_is_ignored() {
    for text in [
        "不要在 /srv 先执行目录巡检，再检查磁盘用量",
        "在 /srv 先不要执行目录巡检，再检查磁盘用量",
        "在 /srv 先执行目录巡检，再不要检查磁盘用量",
        "在 /srv 先执行目录巡检，若失败再检查磁盘用量",
        "在 /srv 先执行目录巡检，再在另一台主机检查磁盘用量",
        "在 /srv 先执行目录巡检，再检查 /tmp 的磁盘用量",
        "在 /srv 先执行目录巡检并在 /tmp 检查磁盘用量",
        "在 /srv 先执行目录巡检，然后删除旧文件",
        "在 /srv 先执行目录巡检，再检查磁盘用量并清理目录",
        "在 /srv 先执行目录巡检，再检查磁盘用量？",
        "在 /srv 先执行目录巡检，再检查磁盘用量，再",
        "在 /srv 先执行目录巡检，再再检查磁盘用量",
        "在 /srv 先执行目录巡检，，再检查磁盘用量",
        "在 /srv 先执行目录巡检\n再检查磁盘用量",
        "在 ./srv 先执行目录巡检，再检查磁盘用量",
    ] {
        assert!(parse_workflow(text).is_err(), "{text}");
    }
}

fn row<'a>(
    step: usize,
    host: &'a str,
    operation: &'a str,
    state: &'a str,
    exit_code: Option<i32>,
) -> OperationReceipt<'a> {
    OperationReceipt {
        step,
        host,
        operation,
        state,
        exit_code,
    }
}

#[test]
fn completion_requires_a_success_for_every_planned_host_and_step() {
    use WorkflowPhase::*;
    let hosts = ["alpha", "beta"];
    let mut rows = [
        row(1, "alpha", "a1", "succeeded", Some(0)),
        row(2, "alpha", "a2", "succeeded", Some(0)),
        row(1, "beta", "b1", "succeeded", Some(0)),
        row(2, "beta", "b2", "succeeded", Some(0)),
    ];
    assert_eq!(
        assess_workflow(2, &hosts, &rows),
        WorkflowAssessment {
            phase: Succeeded,
            succeeded: 4,
            expected: 4
        }
    );
    assert_eq!(
        assess_workflow(2, &hosts, &rows[..3]),
        WorkflowAssessment {
            phase: Unknown,
            succeeded: 3,
            expected: 4
        }
    );
    for (state, code, phase) in [
        ("queued", None, Active),
        ("starting", None, Active),
        ("running", None, Active),
        ("waiting", None, Active),
        ("blocked", None, Blocked),
        ("failed", Some(2), Failed),
        ("failed", None, Failed),
        ("unknown", None, Unknown),
        ("succeeded", None, Unknown),
        ("succeeded", Some(1), Unknown),
        ("failed", Some(0), Unknown),
        ("failed", Some(256), Unknown),
        ("running", Some(0), Unknown),
    ] {
        rows[3] = row(2, "beta", "b2", state, code);
        assert_eq!(
            assess_workflow(2, &hosts, &rows),
            WorkflowAssessment {
                phase,
                succeeded: 3,
                expected: 4
            },
            "{state} {code:?}"
        );
    }
}

#[test]
fn ambiguous_receipts_and_invalid_contracts_never_establish_success() {
    use WorkflowPhase::*;
    let first = row(1, "alpha", "a1", "succeeded", Some(0));
    for contradictory in [
        first,
        row(2, "alpha", "", "succeeded", Some(0)),
        row(2, "alpha", "a1", "succeeded", Some(0)),
        row(2, "beta", "b2", "succeeded", Some(0)),
        row(0, "alpha", "a2", "succeeded", Some(0)),
        row(3, "alpha", "a2", "succeeded", Some(0)),
    ] {
        assert_eq!(
            assess_workflow(2, &["alpha"], &[first, contradictory]).phase,
            Unknown
        );
    }
    for (steps, hosts) in [
        (0, vec!["alpha"]),
        (2, vec![]),
        (1, vec!["alpha", "alpha"]),
        (1, vec![" "]),
        (usize::MAX, vec!["a", "b"]),
    ] {
        assert_eq!(assess_workflow(steps, &hosts, &[]).phase, Unknown);
    }
}

#[test]
fn dependencies_require_success_from_every_host_and_a_failed_predecessor_blocks_followups() {
    use WorkflowPhase::*;
    let first = row(1, "alpha", "a1", "queued", None);
    let second = row(2, "alpha", "a2", "waiting", None);
    let assess = |rows: &[OperationReceipt<'_>]| assess_workflow(2, &["alpha"], rows).phase;
    assert_eq!(assess(&[second, first]), Queued);
    assert_eq!(
        assess(&[
            first,
            OperationReceipt {
                state: "running",
                ..second
            }
        ]),
        Unknown
    );
    assert_eq!(
        assess(&[
            OperationReceipt {
                state: "failed",
                ..first
            },
            OperationReceipt {
                state: "blocked",
                ..second
            }
        ]),
        Failed
    );
    let alpha_done = [
        OperationReceipt {
            state: "succeeded",
            exit_code: Some(0),
            ..first
        },
        OperationReceipt {
            state: "running",
            ..second
        },
    ];
    let beta_waiting = [
        row(1, "beta", "b1", "queued", None),
        row(2, "beta", "b2", "waiting", None),
    ];
    assert_eq!(
        assess_workflow(2, &["alpha", "beta"], &[alpha_done, beta_waiting].concat()).phase,
        Unknown
    );
}

#[test]
fn rejects_the_entire_request_if_the_step_limit_is_exceeded() {
    let eight = format!("在 /data 先执行目录巡检{}", "，再检查磁盘用量".repeat(7));
    assert_eq!(parse_workflow(&eight).unwrap().unwrap().steps.len(), 8);
    assert!(parse_workflow(&(eight + "，再执行目录巡检"))
        .unwrap_err()
        .contains("8"));
}
