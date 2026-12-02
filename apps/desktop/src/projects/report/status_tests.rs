use super::*;
use serde_json::json;

#[test]
fn saved_stop_reason_distinguishes_review_evidence_from_legacy_exhaustion() {
    for (reason, label) in [
        ("insufficient_evidence", "可用于综述的证据不足"),
        ("evidence_exhausted", "本轮取证已结束"),
    ] {
        let turn: ChatTurn = serde_json::from_value(json!({
            "action": "research", "mode": "model", "user": "研究发现", "answer": "已收录题录。", "evidence": [],
            "agent_run": {"iterations": 1, "max_iterations": 10, "tool_calls": 1, "stop_reason": reason}
        })).unwrap();
        for format in [Format::Markdown, Format::Text] {
            let report = render(
                1,
                std::slice::from_ref(&turn),
                ReportSettings {
                    format,
                    ..ReportSettings::default()
                },
            );
            assert!(report.contains(label));
            assert!(!report.contains("没有更多可用书目"));
        }
    }
}
