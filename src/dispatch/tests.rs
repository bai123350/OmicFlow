use super::*;
use crate::monitor::Availability;
use crate::resources::Resources;

#[test]
fn routes_the_complete_instruction_and_preserves_quoted_paths() {
    for (question, kind, target, workdir) in [
        (
            "请在 /srv/project 执行目录巡检",
            JobKind::Directory,
            Target::Auto,
            "/srv/project",
        ),
        (
            "在所有服务器的 /data 执行磁盘用量检查。",
            JobKind::Disk,
            Target::All,
            "/data",
        ),
        (
            "请检查 /srv 的磁盘用量",
            JobKind::Disk,
            Target::Auto,
            "/srv",
        ),
        (
            "在所有服务器的/data执行目录巡检",
            JobKind::Directory,
            Target::All,
            "/data",
        ),
        (
            "请在 node-02 上检查 “/数据/项目 A” 的磁盘用量",
            JobKind::Disk,
            Target::Host("node-02".into()),
            "/数据/项目 A",
        ),
        (
            "在 node-01 的 /data 执行目录巡检",
            JobKind::Directory,
            Target::Host("node-01".into()),
            "/data",
        ),
    ] {
        assert_eq!(
            parse_request(question).unwrap(),
            Some(JobRequest {
                kind,
                target,
                workdir: workdir.into()
            }),
            "{question}"
        );
    }
}

#[test]
fn questions_partial_instructions_and_extra_conditions_do_not_dispatch() {
    assert_eq!(parse_request("哪台服务器的内存最多？").unwrap(), None);
    assert_eq!(parse_request("请在 gpu-01 上查看 CPU").unwrap(), None);
    assert_eq!(parse_request("目录巡检的原理是什么？").unwrap(), None);
    for question in [
        "不要在 /srv 执行目录巡检",
        "如果在 /srv 执行目录巡检会怎样？",
        "在 ./docs 执行目录巡检",
        "在 /data 执行目录巡检然后删除旧文件",
        "在 /data 执行目录巡检并在 /tmp 检查磁盘用量",
        "在 /tmp 执行磁盘用量检查（只用有 GPU 的节点）",
        "在 /tmp 运行训练任务",
        "请在用户指定的机器执行脚本",
        "在 /tmp，内存不足时 执行目录巡检",
        "如果磁盘快满了在 /tmp 执行目录巡检",
        "请执行目录巡检",
        "在 /tmp 执行目录巡检？",
    ] {
        assert!(parse_request(question).is_err(), "{question}");
    }
}

fn healthy(mem: u64, cpu: Option<f64>) -> HostStatus {
    HostStatus {
        status: Availability::Ok,
        stale: false,
        last_success_ms: Some(42),
        consecutive_failures: 0,
        error: None,
        resources: Some(Resources {
            memory_available_bytes: Some(mem),
            cpu_percent: cpu,
            ..Default::default()
        }),
    }
}

fn request(target: Target) -> JobRequest {
    JobRequest {
        kind: JobKind::Disk,
        workdir: "/srv".into(),
        target,
    }
}

#[test]
fn auto_selection_returns_ordered_fallbacks_and_accounts_for_active_jobs() {
    let hosts = BTreeMap::from([
        ("busy".into(), healthy(999, Some(0.0))),
        ("small".into(), healthy(1, Some(1.0))),
        ("calm".into(), healthy(100, Some(5.0))),
        ("hot".into(), healthy(100, Some(90.0))),
        ("warming".into(), healthy(100, None)),
        (
            "stale".into(),
            HostStatus {
                stale: true,
                ..healthy(2000, Some(1.0))
            },
        ),
    ]);
    let jobs = BTreeMap::from([("busy".into(), 1)]);
    let candidates = candidates(&request(Target::Auto), &hosts, &jobs).unwrap();
    assert_eq!(
        candidates
            .iter()
            .map(|a| a.host.as_str())
            .collect::<Vec<_>>(),
        ["calm", "hot", "warming", "small", "busy"]
    );
    assert!(candidates[0].reason.contains("CPU"));
}

#[test]
fn explicit_scope_is_never_substituted_or_partially_dispatched() {
    let hosts = BTreeMap::from([
        ("good".into(), healthy(5, None)),
        (
            "bad".into(),
            HostStatus {
                status: Availability::Degraded,
                ..healthy(8, None)
            },
        ),
    ]);
    let active = BTreeMap::new();
    for name in ["bad", "unknown"] {
        assert!(
            candidates(&request(Target::Host(name.into())), &hosts, &active)
                .unwrap_err()
                .contains(name)
        );
    }
    assert!(candidates(&request(Target::All), &hosts, &active)
        .unwrap_err()
        .contains("bad"));
    assert_eq!(
        candidates(&request(Target::Host("good".into())), &hosts, &active).unwrap()[0].host,
        "good"
    );
    assert!(candidates(&request(Target::Auto), &BTreeMap::new(), &active).is_err());
}

#[test]
fn exact_subsets_are_all_or_nothing_and_a_pronoun_requires_a_binding() {
    let job = parse_request("在 node-b、node-a 的 /data 执行目录巡检")
        .unwrap()
        .unwrap();
    assert_eq!(
        job.target,
        Target::Hosts(vec!["node-b".into(), "node-a".into()])
    );
    let pronoun = parse_request("在它的 /data 执行目录巡检").unwrap().unwrap();
    assert_eq!(pronoun.target, Target::Focused);
    let mut hosts = BTreeMap::from([
        ("node-a".into(), healthy(2, None)),
        ("node-b".into(), healthy(1, None)),
        ("skip-me".into(), healthy(30, None)),
    ]);
    assert!(candidates(&pronoun, &hosts, &BTreeMap::new()).is_err());
    assert_eq!(
        candidates(&job, &hosts, &BTreeMap::new())
            .unwrap()
            .into_iter()
            .map(|a| a.host)
            .collect::<Vec<_>>(),
        ["node-a", "node-b"]
    );
    hosts.remove("node-b");
    assert!(candidates(&job, &hosts, &BTreeMap::new())
        .unwrap_err()
        .contains("node-b"));
    hosts.insert(
        "node-b".into(),
        HostStatus {
            stale: true,
            ..healthy(1, None)
        },
    );
    assert!(candidates(&job, &hosts, &BTreeMap::new())
        .unwrap_err()
        .contains("node-b"));
    for invalid in [
        "node-a、",
        "、node-a",
        "node-a、所有服务器",
        "node-a、内存最多的",
    ] {
        assert!(parse_request(&format!("在 {invalid} 的 /data 执行目录巡检")).is_err());
    }
}
