use super::*;
use crate::resources::Resources;

fn host(cpu: f64, mem_gib: u64, stale: bool) -> HostStatus {
    HostStatus {
        status: Availability::Ok,
        stale,
        last_success_ms: Some(5_678_901),
        consecutive_failures: 0,
        error: Some("private SSH data".into()),
        resources: Some(Resources {
            cpu_percent: Some(cpu),
            memory_available_bytes: Some(mem_gib * 1024u64.pow(3)),
            ..Default::default()
        }),
    }
}

fn fleet() -> Fleet {
    Fleet::from([
        ("lab".into(), host(70.0, 12, false)),
        ("lab-gpu".into(), host(12.0, 7, false)),
        ("offline".into(), host(1.0, 100, true)),
    ])
}

fn ask(chat: &mut Conversation, q: &str, hosts: &Fleet) -> ChatTurn {
    chat.apply(chat.local_plan(q, hosts), q, hosts, "local")
        .unwrap()
}

#[test]
fn generic_continuation_displays_the_models_clarifying_question() {
    let mut chat = Conversation::default();
    let mut plan = Plan::new(Action::Clarify);
    plan.message = Some("希望继续检索哪方面的文献？".into());
    let turn = chat.apply(plan, "继续", &fleet(), "model").unwrap();
    assert_eq!(turn.answer, "希望继续检索哪方面的文献？");
}

#[test]
fn numbered_abstract_reads_retain_their_bibliography_until_the_topic_changes() {
    use crate::agent::research_loop::{PubmedRead, PubmedSource, ResearchToolStatus};
    let source = |id, pmid: &str| PubmedSource {
        id,
        pmid: pmid.into(),
    };
    let mapping = PubmedBibliography::new(
        Some("project-a"),
        vec![
            source(1, "100"),
            source(1, "100"),
            source(2, "200"),
            source(2, "201"),
            source(3, "300"),
            source(4, "300"),
            source(5, "invalid"),
            source(6, "600"),
        ],
    )
    .unwrap();
    assert_eq!(mapping.sources, [source(1, "100"), source(6, "600")]);
    let mut chat = Conversation::default();
    let mut tool = ResearchToolActivity {
        database_searches: Vec::new(),
        source_providers: Vec::new(),
        label: "PubMed".into(),
        status: ResearchToolStatus::Succeeded,
        pubmed_bibliography: Some(mapping.clone()),
        pubmed_read: None,
        dataset_search: None,
        can_continue: false,
        continuation_project: None,
        source_relations: vec![],
        synthesis_sources: None,
        source_evidence: None,
    };
    chat.record_pubmed_result(
        Some(("origin", "binding".into())),
        "查文献",
        "书目".into(),
        Vec::new(),
        Some(tool.clone()),
    );
    tool.pubmed_bibliography = None;
    tool.pubmed_read = Some(PubmedRead {
        bibliography_request_id: "origin".into(),
        source_id: 6,
        pmid: "600".into(),
    });
    for index in 0..=HISTORY {
        chat.record_pubmed_result(
            Some((&format!("read-{index}"), "binding".into())),
            "读摘要",
            "摘要".into(),
            Vec::new(),
            Some(tool.clone()),
        );
    }
    assert!(!chat
        .history()
        .iter()
        .any(|t| t.request_id.as_deref() == Some("origin")));
    let mut reopened: Conversation =
        serde_json::from_value(serde_json::to_value(&chat).unwrap()).unwrap();
    assert_eq!(reopened.pubmed_bibliography("origin"), Some(&mapping));
    assert!(reopened.pubmed_bibliography("unknown").is_none());
    assert!(reopened
        .pubmed_bibliography("origin")
        .unwrap()
        .pmid(2)
        .is_none());
    reopened.record_research("另一项工作", "结果".into());
    assert!(reopened.pubmed_bibliography("origin").is_none());
}

#[test]
fn historical_turns_without_tool_activity_keep_their_saved_agent_run() {
    let turn: ChatTurn = serde_json::from_value(json!({
        "action": "literature_search",
        "user": "调研文献：example",
        "answer": "资料清单",
        "mode": "model",
        "evidence": [],
        "agent_run": {"iterations": 2, "max_iterations": 10, "tool_calls": 1, "stop_reason": "completed"}
    }))
    .unwrap();
    assert!(turn.research_tool.is_none());
    assert_eq!(turn.agent_run.unwrap().tool_calls, 1);
    assert!(serde_json::to_value(turn)
        .unwrap()
        .get("research_tool")
        .is_none());
}

#[test]
fn literature_cursor_survives_reopen_only_for_its_last_request_and_project() {
    let receipt = json!({
        "action":"literature_search", "request_id":"research-1", "user":"调研文献：主题",
        "answer":"一份书目", "mode":"model", "evidence":[],
        "agent_run":{"iterations":2,"max_iterations":10,"tool_calls":1,"stop_reason":"completed"}
    });
    let mut chat: Conversation = serde_json::from_value(json!({"turns":[receipt]})).unwrap();
    assert!(chat.literature_cursor(Some("project-a")).is_none());
    let payload = json!({"query":"host-stored scientific topic","retstart":5});
    chat.remember_literature_cursor(Some("project-a"), "another-request", payload.clone());
    assert!(chat.literature_cursor(Some("project-a")).is_none());
    chat.remember_literature_cursor(Some("project-a"), "research-1", payload.clone());
    let mut state = serde_json::to_value(&chat).unwrap();
    let mut reopened: Conversation = serde_json::from_value(state.clone()).unwrap();
    assert_eq!(
        reopened.literature_cursor(Some("project-a")),
        Some(&payload)
    );
    assert!(reopened.literature_cursor(None).is_none());
    assert!(reopened.literature_cursor(Some("project-b")).is_none());
    assert!(!reopened
        .model_context(&Fleet::new())
        .to_string()
        .contains("host-stored"));

    state["turns"][0]["request_id"] = "different-request".into();
    let mismatched: Conversation = serde_json::from_value(state).unwrap();
    assert!(mismatched.literature_cursor(Some("project-a")).is_none());

    reopened.replay_literature_search("上次的结果").unwrap();
    assert!(reopened.literature_cursor(Some("project-a")).is_none());
    ask(&mut chat, "有哪些服务器", &Fleet::new());
    assert!(chat.literature_cursor(Some("project-a")).is_none());
    assert!(serde_json::to_value(chat)
        .unwrap()
        .get("literature_cursor")
        .is_none());
}

#[test]
fn last_task_survives_legacy_history_rotation_and_new_research_replaces_it() {
    let mut chat = Conversation::default();
    chat.record_assignment("task-id", "巡检", "已接受".into(), &[], &Fleet::new());
    let mut legacy = serde_json::to_value(chat).unwrap();
    legacy.as_object_mut().unwrap().remove("latest_task");
    let mut restored: Conversation = serde_json::from_value(legacy).unwrap();
    for _ in 0..HISTORY + 1 {
        ask(&mut restored, "有哪些服务器", &Fleet::new());
    }
    assert!(restored
        .history()
        .iter()
        .all(|turn| turn.request_id.is_none()));
    assert_eq!(
        restored.latest_task().unwrap().request_id.as_deref(),
        Some("task-id")
    );
    restored.record_research("整理文献目录", "资料清单".into());
    for _ in 0..HISTORY + 1 {
        ask(&mut restored, "有哪些服务器", &Fleet::new());
    }
    assert_eq!(restored.latest_task().unwrap().answer, "资料清单");
    assert!(!restored
        .model_context(&Fleet::new())
        .to_string()
        .contains("资料清单"));
}

#[test]
fn local_windows_queries_use_the_local_sample_even_after_a_remote_query() {
    let mut hosts = fleet();
    let mut chat = Conversation::default();
    let remote = hosts.keys().next().unwrap().clone();
    ask(&mut chat, &format!("{remote} 的 CPU 呢"), &hosts);
    let absent = ask(&mut chat, "本机的 CPU 呢", &hosts);
    assert_eq!(absent.action, Action::Clarify);
    assert!(absent.evidence.is_empty());
    hosts.insert(
        crate::agent::node::LOCAL_WINDOWS.into(),
        host(15.0, 7, false),
    );
    let local = ask(&mut chat, "本机的 CPU 呢", &hosts);
    assert_eq!(local.action, Action::InspectHost);
    assert_eq!(local.evidence[0].host, crate::agent::node::LOCAL_WINDOWS);
}

#[test]
fn binds_the_named_host_and_follows_up_using_new_observations() {
    let mut chat = Conversation::default();
    let mut hosts = fleet();
    let result = ask(&mut chat, "lab-gpu 的 CPU 呢？", &hosts);
    assert_eq!(result.evidence.len(), 1);
    assert_eq!(result.evidence[0].host, "lab-gpu");
    assert!(result.answer.contains("12.0%"));
    hosts.insert("lab-gpu".into(), host(27.0, 8, false));
    assert!(ask(&mut chat, "它的 CPU 呢？", &hosts)
        .answer
        .contains("27.0%"));
    assert_eq!(ask(&mut chat, "lab 呢？", &hosts).evidence[0].host, "lab");
    assert!(ask(&mut chat, "未登记的 lab-33 呢？", &hosts)
        .evidence
        .is_empty());
    hosts.remove("lab");
    assert!(ask(&mut chat, "它的负载如何？", &hosts).evidence.is_empty());
}

#[test]
fn ranking_excludes_stale_and_missing_data_and_remembers_the_winner() {
    let mut chat = Conversation::default();
    let mut hosts = fleet();
    let ranked = ask(&mut chat, "哪台服务器最空闲？", &hosts);
    assert_eq!(ranked.evidence.len(), 2);
    assert_eq!(ranked.evidence[0].host, "lab-gpu");
    assert!(ranked.answer.contains("2 / 3"));
    assert!(ask(&mut chat, "它的内存呢？", &hosts)
        .answer
        .contains("7.00 GiB"));
    assert_eq!(
        ask(&mut chat, "可用内存最多的是哪台？", &hosts).evidence[0].host,
        "lab"
    );
    for state in hosts.values_mut() {
        state.stale = true;
    }
    let no_data = ask(&mut chat, "哪台可用内存最多？", &hosts);
    assert!(no_data.evidence.is_empty());
    assert!(!no_data.answer.contains("100.00"));
    let historical = ask(&mut chat, "offline 的 CPU", &hosts);
    assert!(historical.evidence[0].stale);
    assert!(!historical.answer.contains("1.0%"));
}

#[test]
fn provider_text_cannot_replace_evidence_or_turn_a_write_into_a_query() {
    let mut chat = Conversation::default();
    let hosts = fleet();
    let mut forged = Plan::new(Action::Discuss);
    forged.message = Some("已重启，CPU 123%".into());
    let answer = chat
        .apply(forged.clone(), "lab 的 CPU", &hosts, "model")
        .unwrap();
    assert!(answer.answer.contains("70.0%"));
    assert!(!answer.answer.contains("123%"));
    let reject = chat
        .apply(forged, "查看 lab 的 CPU 然后重启", &hosts, "model")
        .unwrap();
    assert_eq!(reject.action, Action::Unsupported);
    assert!(reject.evidence.is_empty());
    assert!(serde_json::from_str::<Plan>(r#"{"action":"shell","message":"x"}"#).is_err());
    assert!(serde_json::from_str::<Plan>(r#"{"action":"help","exec":"x"}"#).is_err());
}

#[test]
fn model_context_is_bounded_and_leaves_tool_contents_on_the_device() {
    let mut chat = Conversation::default();
    let hosts = fleet();
    for _ in 0..20 {
        ask(&mut chat, "lab 的 CPU", &hosts);
    }
    let mut prose = Plan::new(Action::Discuss);
    prose.message = Some("用于解释的文字".repeat(250));
    chat.apply(prose, "解释一下负载的原理", &hosts, "model")
        .unwrap();
    let context = chat.model_context(&hosts);
    assert_eq!(chat.history().len(), 16);
    assert_eq!(context["recent_dialogue"].as_array().unwrap().len(), 1);
    assert!(
        context["recent_dialogue"][0]["reply"]
            .as_str()
            .unwrap()
            .chars()
            .count()
            <= 400
    );
    let wire = context.to_string();
    for private in ["private SSH data", "70.0%", "5678901"] {
        assert!(!wire.contains(private));
    }
    assert!(validate_question("   ").is_err());
    assert!(chat
        .apply(Plan::new(Action::Help), &"测".repeat(2000), &hosts, "local")
        .is_err());
    assert_eq!(chat.history().len(), 16);
    let restored: Conversation =
        serde_json::from_str(&serde_json::to_string(&chat).unwrap()).unwrap();
    assert_eq!(restored.focus(), Some("lab"));
}

#[test]
fn adaptive_dialogue_keeps_earlier_and_latest_details_in_scoped_planning() {
    let mut chat = Conversation::default();
    let scope = DialogueScope {
        project: Some("orchid"),
        depth: 3,
        new_topic: false,
    };
    for (i, width) in [270, 605].into_iter().enumerate() {
        let question = format!("{}用户代号{i}{}", "甲".repeat(width), "乙".repeat(width));
        let reply = format!("{}答复代号{i}{}", "前".repeat(width), "后".repeat(width));
        chat.local_turn(Action::Discuss, &question, reply);
        chat.bind_latest_dialogue(scope);
    }
    let restored: Conversation = serde_json::from_value(json!(chat)).unwrap();
    let ctx = restored.planning_context(&Fleet::new(), scope);
    let dialogue = ctx["recent_dialogue"].as_array().unwrap();
    assert_eq!(dialogue.len(), 2);
    assert!(ctx.to_string().len() < crate::agent::memory::CONTEXT_BYTES);
    for (row, turn) in dialogue.iter().zip(restored.history()) {
        assert_eq!(row["question"], turn.user);
        assert_eq!(row["reply"], turn.answer);
    }
    for restricted in [
        DialogueScope {
            project: Some("other"),
            ..scope
        },
        DialogueScope { depth: 0, ..scope },
        DialogueScope {
            new_topic: true,
            ..scope
        },
    ] {
        assert_eq!(
            restored.planning_context(&Fleet::new(), restricted)["recent_dialogue"],
            json!([])
        );
    }
}

#[test]
fn dialogue_excerpts_keep_followup_references_at_the_end() {
    let mut chat = Conversation::default();
    let question = format!("请解释{}，关注编号 Q-172。", "测".repeat(155));
    let reply = format!("实验结论：{}，最终编号 R-401。", "🧪".repeat(410));
    chat.local_turn(Action::Discuss, &question, reply);
    let recent = chat.recent_dialogue(1);
    for (field, start, end, limit) in [
        ("question", "请解释", "Q-172。", 160),
        ("reply", "实验结论", "R-401。", 400),
    ] {
        let excerpt = recent[0][field].as_str().unwrap();
        assert!(excerpt.starts_with(start));
        assert!(excerpt.ends_with(end));
        assert!(excerpt.contains('…'));
        assert_eq!(excerpt.chars().count(), limit);
    }
    let exact = "🧪".repeat(400);
    chat.local_turn(Action::Discuss, "简短问题", exact.clone());
    assert_eq!(
        chat.recent_dialogue(1)[0],
        json!({"question":"简短问题","reply":exact})
    );
}

#[test]
fn provider_history_excludes_legacy_discussion_that_used_local_research_or_report_commands() {
    let mut chat = Conversation::default();
    chat.local_turn(
        Action::Discuss,
        "检索文献：private experiment",
        "private details".into(),
    );
    chat.local_turn(
        Action::Discuss,
        "任务结果：private-run-7",
        "private output from an earlier release".into(),
    );
    chat.local_turn(
        Action::Discuss,
        "解释随机抽样",
        "ordinary discussion".into(),
    );
    let dialogue = chat.model_context(&Fleet::new())["recent_dialogue"].to_string();
    assert!(!dialogue.contains("private"));
    assert!(dialogue.contains("ordinary discussion"));
    let forged = chat
        .apply(
            Plan::new(Action::LiteratureSearch),
            "讨论未来的研究方法",
            &Fleet::new(),
            "model",
        )
        .unwrap();
    assert_ne!(forged.action, Action::LiteratureSearch);
}

#[test]
fn comparisons_with_current_models_keep_the_discussion_reply_after_a_host_query() {
    let mut chat = Conversation::default();
    let hosts = fleet();
    ask(&mut chat, "lab 的 CPU", &hosts);
    let mut proposal = Plan::new(Action::Discuss);
    let reply = "JEPA 预测特征，典型的自回归语言模型预测下一个词元。";
    proposal.message = Some(reply.into());
    for question in [
        "跟现在的LLM有啥区别",
        "它和当前的大语言模型有哪些区别？",
        "和目前的 GPT-4 相比有什么不同？",
    ] {
        let turn = chat
            .apply(proposal.clone(), question, &hosts, "model")
            .unwrap();
        assert!(turn.answer.ends_with(reply), "{question}: {}", turn.answer);
        assert_eq!(turn.action, Action::Discuss);
        assert!(turn.evidence.is_empty());
    }
}

#[test]
fn ordinary_followups_never_bind_the_fleet_by_verb_or_ranking_alone() {
    let mut hosts = fleet();
    hosts.insert(
        crate::agent::node::LOCAL_WINDOWS.into(),
        host(10.0, 8, false),
    );
    let mut chat = Conversation::default();
    let mut proposal = Plan::new(Action::Discuss);
    proposal.message = Some("根据已保存的条目作答。".into());
    for question in [
        "这些里面有哪些来自人体？",
        "列出正常胃组织样本",
        "列出GWAS相关的",
        "把它们按样本量从高到低汇总",
        "目前哪个数量最多？",
        "这些细胞的采样状态如何？",
        "它们能做什么？",
        "有哪些机器学习方法？",
        "List all programs for downloading samples",
        "List host response studies",
        "列出 memory T cells 的样本",
        "Show the samples with the highest viral load",
    ] {
        ask(&mut chat, "lab 的 CPU", &hosts);
        assert_eq!(
            chat.local_plan(question, &hosts).action,
            Action::Discuss,
            "{question}"
        );
        let turn = chat
            .apply(proposal.clone(), question, &hosts, "model")
            .unwrap();
        assert_eq!(turn.action, Action::Discuss, "{question}");
        assert!(
            turn.answer.ends_with("根据已保存的条目作答。"),
            "{question}"
        );
        assert!(turn.evidence.is_empty());
    }
}

#[test]
fn a_model_cannot_turn_a_discussion_into_host_inspection() {
    let hosts = fleet();
    let mut chat = Conversation::default();
    ask(&mut chat, "lab 的 CPU", &hosts);
    for action in [Action::ListHosts, Action::InspectHost, Action::RankHosts] {
        let mut forged = Plan::new(action);
        forged.host = Some("lab".into());
        forged.metric = Some(Metric::Cpu);
        forged.order = Some(Order::Min);
        let turn = chat
            .apply(forged, "这些里面有哪些来自人体？", &hosts, "model")
            .unwrap();
        assert!(turn.evidence.is_empty());
        assert!(!turn.answer.contains("lab"));
    }
}

#[test]
fn short_status_questions_only_inherit_an_immediate_host_subject() {
    let hosts = fleet();
    let mut chat = Conversation::default();
    ask(&mut chat, "lab 的 CPU", &hosts);
    assert_eq!(
        ask(&mut chat, "它的状态呢？", &hosts).action,
        Action::InspectHost
    );
    ask(&mut chat, "解释一下单细胞测序", &hosts);
    assert_eq!(
        ask(&mut chat, "它的状态呢？", &hosts).action,
        Action::Discuss
    );
    assert_eq!(
        ask(&mut chat, "列出所有主机", &hosts).action,
        Action::ListHosts
    );
    assert_eq!(
        ask(&mut chat, "list hosts", &hosts).action,
        Action::ListHosts
    );
}

#[test]
fn distinguishes_live_readings_from_general_technical_discussion() {
    let mut chat = Conversation::default();
    let hosts = fleet();
    ask(&mut chat, "lab 的状态", &hosts);
    let mut proposal = Plan::new(Action::Discuss);
    proposal.message = Some("示例文字".into());
    let live = chat
        .apply(
            proposal.clone(),
            "它的 CPU 现在是什么状态？",
            &hosts,
            "model",
        )
        .unwrap();
    assert_eq!(live.action, Action::InspectHost);
    assert!(live.answer.contains("70.0%"));
    assert!(!live.answer.contains("示例文字"));
    for question in ["当前 alpha 的 CPU 有什么区别？", "alpha 现在是什么状态？"] {
        let turn = chat
            .apply(proposal.clone(), question, &hosts, "model")
            .unwrap();
        assert_eq!(turn.action, Action::Clarify, "{question}");
        assert!(turn.evidence.is_empty());
        assert!(!turn.answer.contains("示例文字"));
    }
    let docs = chat
        .apply(proposal, "什么是 CPU 使用率？", &hosts, "model")
        .unwrap();
    assert_eq!(docs.action, Action::Discuss);
    assert!(docs.evidence.is_empty());
    assert!(docs.answer.contains("示例文字"));
    assert!(ask(&mut chat, "当前 127.0.0.3 的 CPU", &hosts)
        .evidence
        .is_empty());
}

#[test]
fn an_explicit_unknown_target_never_reuses_the_previous_or_only_host() {
    let only_lab = Fleet::from([("lab".into(), host(70.0, 12, false))]);
    for hosts in [&only_lab, &fleet()] {
        let mut chat = Conversation::default();
        assert_eq!(ask(&mut chat, "CPU on lab?", hosts).evidence[0].host, "lab");
        for q in [
            "CPU on alpha?",
            "memory for server alpha?",
            "load of alpha?",
        ] {
            let turn = ask(&mut chat, q, hosts);
            assert_eq!(turn.action, Action::Clarify, "{q}");
            assert!(turn.evidence.is_empty(), "{q}");
        }
        assert_eq!(
            ask(&mut chat, "CPU on this host?", hosts).evidence[0].host,
            "lab"
        );
    }
}

#[test]
fn prose_edits_and_statistical_questions_allow_discussion() {
    let hosts = fleet();
    let chat = Conversation::default();
    for question in ["帮我修改这段摘要润色", "科研中如何清理离群值？"] {
        assert_eq!(chat.local_plan(question, &hosts).action, Action::Discuss);
    }
    for question in [
        "修改这段摘要，然后删除目录",
        "如何清理离群值，然后重启 lab",
        "帮我修改服务器上的文件",
    ] {
        assert_eq!(
            chat.local_plan(question, &hosts).action,
            Action::Unsupported
        );
    }
}

#[test]
fn defining_a_term_on_a_named_host_does_not_query_or_modify_it() {
    let mut chat = Conversation::default();
    let hosts = fleet();
    for q in [
        "lab 上的 CPU 使用率是什么意思？",
        "lab 上的释放内存是什么意思？",
    ] {
        let turn = ask(&mut chat, q, &hosts);
        assert_eq!(turn.action, Action::Discuss, "{q}");
        assert!(turn.evidence.is_empty());
    }
    let live = ask(&mut chat, "lab 当前的 CPU 状态是什么？", &hosts);
    assert_eq!(live.action, Action::InspectHost);
    assert_eq!(live.evidence[0].host, "lab");
    for q in [
        "请在 lab 上释放内存",
        "解释一下 CPU 原理，然后在 lab 上释放内存",
    ] {
        assert_eq!(ask(&mut chat, q, &hosts).action, Action::Unsupported, "{q}");
    }
}

#[test]
fn fleet_and_named_host_queries_include_the_requested_metric() {
    let mut chat = Conversation::default();
    let hosts = fleet();
    let memory = ask(&mut chat, "所有服务器的可用内存是多少", &hosts);
    assert_eq!(memory.action, Action::ListHosts);
    assert_eq!(memory.evidence.len(), 3);
    assert!(memory.answer.contains("12.00 GiB"));
    assert!(memory.answer.contains("7.00 GiB"));
    assert!(!memory.answer.contains("100.00 GiB"));
    let cpu = ask(&mut chat, "lab 和 lab-gpu 的 CPU", &hosts);
    assert_eq!(cpu.action, Action::ListHosts);
    assert_eq!(cpu.evidence.len(), 2);
    assert!(cpu.answer.contains("70.0%"));
    assert!(cpu.answer.contains("12.0%"));
    assert!(!cpu.answer.contains("offline"));
}

#[test]
fn research_questions_about_methods_are_not_fleet_queries() {
    let mut conversation = Conversation::default();
    let hosts = fleet();
    for question in [
        "有哪些方法可以比较两组实验结果？",
        "汇总文献中常见的评估方法",
        "当前这项研究应该采集多少数据？",
        "当前实验温度应该设为多少？",
    ] {
        let turn = ask(&mut conversation, question, &hosts);
        assert_eq!(turn.action, Action::Discuss, "{question}");
        assert!(turn.evidence.is_empty());
    }
}

#[test]
fn job_pronouns_follow_only_the_last_unambiguous_result() {
    let hosts = fleet();
    let mut chat = Conversation::default();
    assert_eq!(chat.dispatch_focus(), None);
    ask(&mut chat, "lab 的 CPU", &hosts);
    assert_eq!(chat.dispatch_focus(), Some("lab"));
    ask(&mut chat, "lab 和 lab-gpu 的 CPU", &hosts);
    assert_eq!(chat.dispatch_focus(), None);
    ask(&mut chat, "哪台服务器最空闲？", &hosts);
    assert_eq!(chat.dispatch_focus(), Some("lab-gpu"));
    chat.record_assignment(
        "req-a",
        "在 lab 的 /tmp 执行目录巡检",
        "已分配".into(),
        &["lab".into()],
        &hosts,
    );
    assert_eq!(chat.dispatch_focus(), Some("lab"));
    chat.record_assignment(
        "req-b",
        "在 bad 的 /tmp 执行目录巡检",
        "未登记 bad".into(),
        &[],
        &hosts,
    );
    assert_eq!(chat.dispatch_focus(), None);
    assert_eq!(chat.focus(), None);
}

#[test]
fn job_reports_are_local_history_and_do_not_export_logs_or_bind_a_host() {
    let hosts = fleet();
    let mut chat = Conversation::default();
    ask(&mut chat, "lab 的 CPU", &hosts);
    let report = chat.record_job_report("任务进度", "私有作业输出".into());
    assert_eq!(report.action, Action::JobReport);
    assert_eq!(report.request_id, None);
    assert_eq!(report.mode, "local");
    assert!(report.evidence.is_empty());
    assert_eq!(chat.history().last().unwrap().answer, report.answer);
    assert_eq!(chat.dispatch_focus(), None);
    assert!(!chat
        .model_context(&hosts)
        .to_string()
        .contains("私有作业输出"));
}
