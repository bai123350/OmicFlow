use serde_json::{json, Value};

#[derive(Clone, Copy)]
pub(super) struct RetrievalProgress {
    pub previous: usize,
    pub total: usize,
}

impl RetrievalProgress {
    pub(super) fn fields(self) -> Value {
        let mut progress = json!({
            "previous_source_count": self.previous,
            "total_source_count": self.total,
            "added_source_count": self.total - self.previous,
        });
        if self.total > self.previous {
            progress["first_added_id"] = (self.previous + 1).into();
            progress["last_added_id"] = self.total.into();
        }
        progress
    }

    pub(super) fn summary(self) -> String {
        format!(
            "本轮新增 {} 条来源，累计 {} 条。",
            self.total - self.previous,
            self.total
        )
    }

    pub(super) fn conflicts_with(self, answer: &str) -> bool {
        if self.total <= self.previous {
            return false;
        }
        // Limit this check to claims about the assistant's ability to retrieve or
        // identify these entries. Limitations on full text and coverage are valid.
        answer.split(['。', '；', '\n']).any(|sentence| {
            let mut outside_scope = false;
            for clause in sentence.split(['，', ',', '：']) {
                let clause = clause.trim().trim_matches('*');
                let statement = ["本轮", "本次", "目前", "当前", "我"]
                    .iter()
                    .find_map(|prefix| clause.strip_prefix(prefix))
                    .unwrap_or(clause);
                if !outside_scope
                    && matches!(
                        statement,
                        "无法执行实时检索"
                            | "无法进行实时检索"
                            | "无法实时检索"
                            | "没有检索到任何文献"
                            | "没有新增文献"
                            | "没有新增记录"
                            | "无法确认哪些是去重后的新增记录"
                            | "尚不能确认哪些是去重后的新增记录"
                            | "无法确认哪些文献是本轮新增的"
                    )
                {
                    return true;
                }
                outside_scope = ["对于", "至于", "针对"]
                    .iter()
                    .any(|prefix| clause.starts_with(prefix))
                    && ["其他数据库", "其它数据库", "未接入", "未覆盖", "未检索"]
                        .iter()
                        .any(|scope| clause.contains(scope));
            }
            false
        })
    }
}
