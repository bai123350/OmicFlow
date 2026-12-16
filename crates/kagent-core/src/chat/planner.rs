use super::{Action, Conversation, Fleet, Metric, Order, Plan};
use crate::agent::node::LOCAL_WINDOWS;

fn includes(text: &str, words: &[&str]) -> bool {
    words.iter().any(|word| text.contains(word))
}

fn host_character(c: char) -> bool {
    c.is_ascii_alphanumeric() || "._-@:[]".contains(c)
}

fn host_tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c| !host_character(c))
        .map(|s| s.trim_matches(|c| c == '.' || c == ':' && !s.contains("::")))
        .filter(|s| !s.is_empty())
}

pub(super) fn mentions<'a>(text: &str, sources: &'a Fleet) -> Vec<&'a String> {
    let mut names = Vec::new();
    if text.contains(LOCAL_WINDOWS) {
        if let Some((key, _)) = sources.get_key_value(LOCAL_WINDOWS) {
            names.push(key);
        }
    }
    for token in host_tokens(text) {
        if let Some((key, _)) = sources.get_key_value(token) {
            if !names.contains(&key) {
                names.push(key);
            }
        }
    }
    names
}

pub(super) fn unknown_name(text: &str, sources: &Fleet) -> bool {
    if text.contains(LOCAL_WINDOWS) && !sources.contains_key(LOCAL_WINDOWS) {
        return true;
    }
    let mut expects_target = false;
    host_tokens(text).any(|token| {
        let t = token.to_ascii_lowercase();
        let target_position = expects_target;
        expects_target = matches!(t.as_str(), "on" | "for" | "of" | "host" | "server" | "node");
        if sources.contains_key(token) {
            return false;
        }
        if token.parse::<std::net::IpAddr>().is_ok() {
            return true;
        }
        if !token.bytes().any(|b| b.is_ascii_alphabetic()) {
            return false;
        }
        let looks_like_id =
            t.contains(['.', '-', '_', '@', ':']) || t.bytes().any(|b| b.is_ascii_digit());
        let metric_word = matches!(
            t.as_str(),
            "cpu"
                | "load"
                | "loadavg"
                | "memory"
                | "mem"
                | "ram"
                | "gib"
                | "gpu"
                | "linux"
                | "ssh"
                | "tmux"
                | "windows"
                | "agent"
                | "kagent"
                | "omicflow"
        );
        // A bare alias in an explicit English target position ("on alpha")
        // must bind even if a previous turn already selected another host.
        let target_alias = target_position
            && !matches!(
                t.as_str(),
                "a" | "an"
                    | "the"
                    | "my"
                    | "this"
                    | "that"
                    | "it"
                    | "all"
                    | "each"
                    | "these"
                    | "those"
                    | "host"
                    | "hosts"
                    | "server"
                    | "servers"
                    | "node"
                    | "nodes"
            );
        looks_like_id || (!metric_word && (!text.is_ascii() || target_alias))
    })
}

impl Conversation {
    pub fn local_plan(&self, question: &str, sources: &Fleet) -> Plan {
        if crate::agent::memory::is_scoped_discussion(question) {
            return Plan::new(Action::Discuss);
        }
        // Host aliases may contain words such as "gpu" or "load". Only use the
        // surrounding request for intent classification.
        let hosts = mentions(question, sources);
        let mut q = String::with_capacity(question.len());
        for part in question.split_inclusive(|c| !host_character(c)) {
            if let Some(token) = host_tokens(part)
                .next()
                .filter(|t| sources.contains_key(*t))
            {
                q.push_str(&part.replacen(token, " ", 1));
            } else {
                q.push_str(part);
            }
        }
        let q = q.trim().to_lowercase();
        // Editing supplied prose and discussing a statistical method use some of
        // the same verbs as host operations. Remove only their explicit objects
        // so another imperative in the same request still reaches the write guard.
        let mut operation_text = q.clone();
        if hosts.is_empty() && !includes(&q, &["文件", "目录", "服务器", "主机", "磁盘", "/", "\\"])
        {
            for object in [
                "这段摘要",
                "以下摘要",
                "这份摘要",
                "这段文字",
                "以下文字",
                "这段论文",
            ] {
                operation_text = operation_text.replace(&format!("修改{object}"), "");
            }
            if includes(&q, &["如何", "怎样", "怎么"]) {
                for phrase in ["清理离群值", "删除离群值", "清理异常值", "删除异常值"]
                {
                    operation_text = operation_text.replace(phrase, "");
                }
            }
        }
        let write = includes(
            &operation_text,
            &[
                "执行",
                "运行命令",
                "重启",
                "关机",
                "删除",
                "清理",
                "释放内存",
                "腾出",
                "杀掉",
                "终止",
                "安装",
                "部署",
                "开机",
                "启动服务",
                "跑实验",
                "发起作业",
                "修改",
                "运行脚本",
                "写入",
                "上传",
                "下载并",
                "清空",
            ],
        ) || host_tokens(&q).any(|w| {
            matches!(
                w,
                "sudo"
                    | "rm"
                    | "reboot"
                    | "shutdown"
                    | "run"
                    | "execute"
                    | "kill"
                    | "restart"
                    | "install"
                    | "delete"
                    | "deploy"
                    | "start"
                    | "bash"
                    | "powershell"
            )
        });
        let conceptual = includes(
            &q,
            &[
                "是什么",
                "什么意思",
                "什么是",
                "原理",
                "怎么理解",
                "如何理解",
                "解释一下",
                "介绍一下",
                "区别",
                "what is",
                "继续解释",
                "上一条建议",
                "第二点",
            ],
        );
        let live = includes(
            &q,
            &[
                "这台", "那台", "它的", "当前", "现在", "目前", "我的", "哪台", "实时", "状态",
                "多少", "此刻",
            ],
        );
        // Naming a host can give context to a definition. A single "what
        // does X mean?" question can also quote the name of a write operation.
        let sentence = q.trim_end_matches(['？', '?', '。', '.']).trim();
        let defines_term = sentence.ends_with("什么意思") || sentence.ends_with("什么含义");
        let standalone = !sentence.contains([',', '，', ';', '；', '。', '？', '?', '\n'])
            && !includes(sentence, &["然后", "顺便", "帮我", "并且", "再"]);
        if conceptual && !live && (!write || (defines_term && standalone)) {
            return Plan::new(Action::Discuss);
        }
        if write {
            return Plan::new(Action::Unsupported);
        }
        if includes(&q, &["帮助", "能做什么", "help", "使用说明"]) {
            return Plan::new(Action::Help);
        }

        let metrics: Vec<_> = [
            (
                Metric::MemoryAvailable,
                includes(&q, &["内存", "memory", "ram"]),
            ),
            (
                Metric::Cpu,
                includes(&q, &["cpu", "处理器", "最空闲", "最闲", "最忙"]),
            ),
            (Metric::Load, includes(&q, &["负载", "load"])),
        ]
        .into_iter()
        .filter_map(|(m, selected)| selected.then_some(m))
        .collect();
        let metric = (metrics.len() == 1).then(|| metrics[0]);
        let unsupported_hardware = includes(&q, &["显存", "gpu", "磁盘"]);
        let unsupported_resource = unsupported_hardware
            || includes(
                &q,
                &[
                    "存储空间",
                    "带宽",
                    "温度",
                    "错误日志",
                    "终端输出",
                    "作业进度",
                ],
            );
        // A time word can describe the concepts being compared. Resolve these
        // questions before an acronym in Chinese prose is treated as a host alias.
        let conceptual_followup = (conceptual || includes(&q, &["相比", "差异", "不同"]))
            && !unsupported_resource
            && !includes(&q, &["这台", "那台", "状态", "采样"]);
        let research_question =
            includes(&q, &["研究", "论文", "文献", "实验", "数据集"]) && !unsupported_hardware;
        if hosts.is_empty()
            && metrics.is_empty()
            && (conceptual_followup || research_question)
            && !includes(&q, &["服务器", "主机", LOCAL_WINDOWS, "节点", "哪台"])
        {
            return Plan::new(Action::Discuss);
        }
        let order = if includes(
            &q,
            &[
                "最低",
                "最少",
                "最空闲",
                "最闲",
                "最小",
                "从低到高",
                "升序",
                "lowest",
                "least",
            ],
        ) {
            Some(Order::Min)
        } else if includes(
            &q,
            &[
                "最高",
                "最多",
                "最充足",
                "最大",
                "最忙",
                "从高到低",
                "降序",
                "highest",
                "most",
            ],
        ) {
            Some(Order::Max)
        } else {
            None
        };
        let list = includes(
            &q,
            &[
                "有哪些",
                "列表",
                "所有",
                "全部",
                "列出",
                "list hosts",
                "哪些服务器",
                "几台",
                "概览",
                "概况",
                "整体",
                "汇总",
                "总览",
            ],
        );
        let operation = !metrics.is_empty()
            || order.is_some()
            || list
            || !hosts.is_empty()
            || includes(
                &q,
                &[
                    "这台",
                    "那台",
                    "它",
                    "服务器",
                    "主机",
                    "状态",
                    "机器",
                    "排行",
                    "哪台",
                    "节点",
                    "采样",
                ],
            );
        if !operation && !live {
            return Plan::new(Action::Discuss);
        }
        if unknown_name(question, sources) {
            return Plan::new(Action::Clarify);
        }
        if unsupported_resource {
            return Plan::new(Action::Unsupported);
        }
        if order.is_some() || includes(&q, &["排行", "哪台", "排名"]) {
            let mut p = Plan::new(Action::RankHosts);
            p.metric = if metrics.len() > 1 {
                None
            } else {
                metric.or(self.metric)
            };
            p.order = order;
            return p;
        }
        if list || hosts.len() > 1 {
            let mut p = Plan::new(Action::ListHosts);
            p.metric = metric;
            return p;
        }
        let mut p = Plan::new(Action::InspectHost);
        p.host = hosts
            .first()
            .map(|h| (*h).to_owned())
            .or_else(|| self.focus().map(str::to_owned))
            .or_else(|| (sources.len() == 1).then(|| sources.keys().next().unwrap().clone()));
        p.metric = metric.or_else(|| {
            if metrics.is_empty() && includes(&q, &["呢", "这个指标", "same metric"]) {
                self.metric
            } else {
                None
            }
        });
        if p.host.is_none() && sources.len() > 1 {
            return Plan::new(Action::Clarify);
        }
        p
    }
}
