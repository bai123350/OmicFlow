use super::*;

#[test]
fn wisp_mount_requires_a_bound_library_and_accepts_no_project_command() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().to_str();
    let config = tmp.path().join(".mcp.json");
    assert_eq!(wisp_study_library(project).unwrap(), None);
    fs::write(
        &config,
        br#"{"mcpServers":{"pubmed":{"type":"http","url":"https://example.test"},"fixture":{"command":"ignored"}}}"#,
    )
    .unwrap();
    assert_eq!(wisp_study_library(project).unwrap(), None);
    fs::write(
        &config,
        br#"{"mcpServers":{"wisp-study":{"type":"stdio","library":"L-1200-0123456789abcdef"}}}"#,
    )
    .unwrap();
    assert_eq!(
        wisp_study_library(project).unwrap().as_deref(),
        Some("L-1200-0123456789abcdef")
    );
    for invalid in [
        br#"{"mcpServers":{"wisp-study":{"type":"http","library":"L-1200-0123456789abcdef"}}}"#.as_slice(),
        br#"{"mcpServers":{"wisp-study":{"type":"stdio","library":"../../other"}}}"#,
        br#"{"mcpServers":{"wisp-study":{"type":"stdio","library":"L-1200-0123456789abcdef","command":"bad.exe"}}}"#,
    ] {
        fs::write(&config, invalid).unwrap();
        assert!(wisp_study_library(project).is_err());
    }
}
