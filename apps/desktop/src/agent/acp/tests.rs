use super::*;
use kagent_core::agent::research_loop::AgentSettings;

fn sample() -> Profile {
    Profile {
        id: "agent-a".into(),
        name: "Reading peer".into(),
        command: "node".into(),
        args: vec!["C:/Program Files/peer.js".into()],
    }
}

#[test]
fn profile_updates_and_deletes_require_current_snapshot() {
    let mut db = crate::storage::test_connection();
    let first = sample();
    let revised = Profile {
        name: "Revised".into(),
        ..first.clone()
    };
    change(&mut db, None, Some(&first)).unwrap();
    change(&mut db, Some(&first), Some(&revised)).unwrap();
    assert!(change(&mut db, Some(&first), None).is_err());
    change(&mut db, Some(&revised), None).unwrap();
    assert!(change(&mut db, Some(&revised), Some(&first)).is_err());
    assert!(list(&db).unwrap().is_empty());
}

#[test]
fn validates_direct_argv_and_scopes_history_to_profile_launch_project_and_session() {
    let profile = sample();
    assert!(profile.validate().is_ok());
    assert!(Profile {
        command: "node test.js".into(),
        ..profile.clone()
    }
    .validate()
    .is_err());
    assert!(Profile {
        args: vec!["one\ntwo".into()],
        ..profile.clone()
    }
    .validate()
    .is_err());
    let path = Path::new("C:/Program Files/node.exe");
    let binding = profile.binding(path, Some("projectA"), 5);
    let mut chat = Conversation::default();
    let mut add = |id: &str, binding: String, answer: &str| {
        chat.record_paper_reading(
            id,
            binding,
            "user",
            ResearchOutcome {
                run: AgentRun::single_decision(AgentSettings::default()),
                answer: answer.into(),
                source_urls: vec![],
                research_tool: None,
            },
        );
    };
    add("owned", binding.clone(), "owned history");
    add(
        "other",
        profile.binding(path, Some("projectB"), 5),
        "other project",
    );
    add(
        "other-session",
        profile.binding(path, Some("projectA"), 6),
        "other session",
    );
    add(
        "old-exe",
        profile.binding(Path::new("new-node"), Some("projectA"), 5),
        "another executable",
    );
    add(
        "other-args",
        Profile {
            args: vec!["another.js".into()],
            ..profile
        }
        .binding(path, Some("projectA"), 5),
        "another adapter",
    );
    let note = "review\n[OmicFlow notebook]\n{\"cells\":[{\"code\":\"x = 2\"}]}";
    assert_eq!(
        prompt_blocks(&chat, &binding, note),
        json!([{"type":"text","text":note}])
    );
    chat.record_paper_reading(
        "excerpt",
        binding.clone(),
        note,
        ResearchOutcome {
            run: AgentRun::single_decision(AgentSettings::default()),
            answer: "private analysis".into(),
            source_urls: vec![],
            research_tool: None,
        },
    );
    let blocks = prompt_blocks(&chat, &binding, "follow up");
    let history = blocks[0]["text"].as_str().unwrap();
    assert!(history.contains("owned history"));
    for excluded in [
        "other project",
        "other session",
        "another executable",
        "another adapter",
        "OmicFlow notebook",
        "private analysis",
    ] {
        assert!(!history.contains(excluded));
    }
    assert_eq!(blocks[1]["text"], "follow up");
}
