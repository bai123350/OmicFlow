//! Node identity shared by resource monitoring and the dispatch policy.

/// The local dashboard node has a reserved identifier outside the accepted
/// OpenSSH alias alphabet. Its identity is independent of its machine name.
pub const LOCAL_WINDOWS: &str = "本机";

pub fn can_run_remote_jobs(enrolled_node: &str) -> bool {
    enrolled_node != LOCAL_WINDOWS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::{candidates, parse_request};
    use crate::monitor::{Availability, HostStatus};
    use crate::resources::Resources;
    use std::collections::BTreeMap;

    #[test]
    fn remote_dispatch_excludes_the_windows_node_for_every_target_mode() {
        let healthy = |memory| HostStatus {
            status: Availability::Ok,
            stale: false,
            last_success_ms: Some(1),
            consecutive_failures: 0,
            error: None,
            resources: Some(Resources {
                memory_available_bytes: Some(memory),
                ..Default::default()
            }),
        };
        let mut fleet = BTreeMap::from([
            (LOCAL_WINDOWS.into(), healthy(999)),
            ("node-a".into(), healthy(1)),
        ]);
        let active = BTreeMap::new();
        for question in [
            "在本机的 /data 执行目录巡检",
            "在 node-a、本机 的 /data 执行目录巡检",
            "在本机的 /data 汇总实验指标",
        ] {
            let request = parse_request(question).unwrap().unwrap();
            assert!(candidates(&request, &fleet, &active)
                .unwrap_err()
                .contains(LOCAL_WINDOWS));
        }
        let auto = parse_request("在 /data 执行目录巡检").unwrap().unwrap();
        let all = parse_request("在所有服务器的 /data 执行目录巡检")
            .unwrap()
            .unwrap();
        for request in [&auto, &all] {
            let names = candidates(request, &fleet, &active)
                .unwrap()
                .into_iter()
                .map(|a| a.host)
                .collect::<Vec<_>>();
            assert_eq!(names, ["node-a"]);
        }
        fleet.remove("node-a");
        assert!(candidates(&auto, &fleet, &active).is_err());
        assert!(candidates(&all, &fleet, &active).is_err());
    }
}
