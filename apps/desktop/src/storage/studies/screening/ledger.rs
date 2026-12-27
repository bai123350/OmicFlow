use super::*;

pub(super) fn ensure(c: &Connection) -> Result<(), String> {
    c.execute_batch("CREATE TABLE IF NOT EXISTS desktop_screen_rounds(
        study INTEGER NOT NULL REFERENCES desktop_studies(id) ON DELETE CASCADE,
        round INTEGER NOT NULL, revision INTEGER NOT NULL, body TEXT NOT NULL, stamp TEXT NOT NULL,
        created TEXT NOT NULL DEFAULT(strftime('%Y-%m-%dT%H:%M:%fZ','now')), PRIMARY KEY(study,round));
        CREATE TABLE IF NOT EXISTS desktop_screen_history(
        study INTEGER NOT NULL,round INTEGER NOT NULL,revision INTEGER NOT NULL,
        paper TEXT NOT NULL, decision TEXT NOT NULL,reason TEXT NOT NULL,stamp TEXT NOT NULL,
        created TEXT NOT NULL DEFAULT(strftime('%Y-%m-%dT%H:%M:%fZ','now')),
        PRIMARY KEY(study,round,revision,paper),
        FOREIGN KEY(study,round) REFERENCES desktop_screen_rounds(study,round) ON DELETE CASCADE);").map_err(db)
}

#[derive(Serialize, Deserialize)]
pub(super) struct Pin {
    pub version: i64,
    pub digest: String,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Round {
    pub study: i64,
    pub round: i64,
    pub include: String,
    pub exclude: String,
    pub paused: bool,
    pub pins: Vec<Pin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel: Option<reviews::Panel>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub identities: Vec<identity::Pair>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub zotero: std::collections::BTreeMap<String, String>,
}

fn terms(text: &str) -> Result<String, String> {
    let cleaned: Vec<_> = text
        .lines()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .collect();
    if cleaned.len() > 32
        || cleaned
            .iter()
            .any(|v| v.chars().count() > 120 || v.chars().any(char::is_control))
    {
        return Err("每组最多 32 个关键词，每行 1 至 120 字。".into());
    }
    Ok(cleaned.join("\n"))
}

pub(super) fn stamp(value: impl Serialize) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&value).expect("screening scalars"))
    )
}

impl Round {
    pub fn new(study: i64, round: i64, include: String, exclude: String) -> Result<Self, String> {
        let include = terms(&include)?;
        let exclude = terms(&exclude)?;
        if include.is_empty() || secret(&json!([include, exclude]), &CredentialSnapshot::read()) {
            return Err("请填写纳入关键词，不得含已配置的凭据。".into());
        }
        Ok(Self {
            study,
            round,
            include,
            exclude,
            paused: false,
            pins: vec![],
            panel: None,
            identities: vec![],
            zotero: Default::default(),
        })
    }

    pub fn save(&self, c: &Connection, revision: i64) -> Result<(), String> {
        let raw = serde_json::to_string(self).map_err(|e| e.to_string())?;
        c.execute("INSERT INTO desktop_screen_rounds(study,round,revision,body,stamp) VALUES(?1,?2,?3,?4,?5)
            ON CONFLICT(study,round) DO UPDATE SET revision=excluded.revision,body=excluded.body,stamp=excluded.stamp",
            params![self.study,self.round,revision,raw,stamp((revision,&raw))]).map_err(db)?;
        Ok(())
    }

    pub fn load(c: &Connection, study: i64, round: i64) -> Result<Self, String> {
        let (rev, raw, hash): (i64, String, String) = c
            .query_row(
                "SELECT revision,body,stamp FROM desktop_screen_rounds WHERE study=?1 AND round=?2",
                params![study, round],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(db)?;
        let result: Round = serde_json::from_str(&raw).map_err(|_| "筛选轮次格式有误。")?;
        if result.study != study
            || result.round != round
            || stamp((rev, &raw)) != hash
            || secret(&json!(result), &CredentialSnapshot::read())
        {
            return Err("筛选标准或快照绑定异常。".into());
        }
        Ok(result)
    }

    pub fn extend(&mut self, c: &Connection, p: &str, versions: Vec<i64>) -> Result<(), String> {
        if versions.is_empty() || self.pins.len() + versions.len() > 100 {
            return Err("每轮请选择 1 至 100 份不同的文献快照。".into());
        }
        let supplemental = !self.pins.is_empty();
        for version in versions {
            if self.pins.iter().any(|pin| pin.version == version) {
                return Err("重复的检索快照。".into());
            }
            let digest = candidates::pin(c, p, self.study, version)?;
            self.pins.push(Pin { version, digest });
        }
        if supplemental {
            // Resolve aliases against existing decision IDs before persisting the extension.
            identity::check_endpoints(self, &rows(c, p, self)?)?;
        }
        Ok(())
    }

    pub fn decide(
        &self,
        c: &Connection,
        p: &str,
        seq: i64,
        ids: Vec<String>,
        decision: Decision,
        reason: &str,
    ) -> Result<(), String> {
        let reason = reason.trim();
        let unique: HashSet<_> = ids.iter().cloned().collect();
        if ids.is_empty()
            || ids.len() > 2000
            || unique.len() != ids.len()
            || reason.is_empty()
            || reason.chars().count() > 1000
            || reason.contains('\0')
            || crate::models::contains_provider_key(reason)
        {
            return Err("请选择不同的文献并填写 1 至 1000 字、不含凭据的理由。".into());
        }
        let available: HashSet<_> = rows(c, p, self)?
            .into_iter()
            .filter(|r| !r.blocked || decision != Decision::Include)
            .map(|r| r.paper.id)
            .collect();
        if !unique.is_subset(&available) {
            return Err("文献不在本轮，或来源失效无法纳入。".into());
        }
        let raw = serde_json::to_string(&decision).map_err(|e| e.to_string())?;
        let mut insert=c.prepare("INSERT INTO desktop_screen_history(study,round,revision,paper,decision,reason,stamp) VALUES(?1,?2,?3,?4,?5,?6,?7)").map_err(db)?;
        for id in ids {
            insert
                .execute(params![
                    self.study,
                    self.round,
                    seq,
                    id,
                    raw,
                    reason,
                    stamp((self.study, self.round, seq, &id, &raw, reason))
                ])
                .map_err(db)?;
        }
        Ok(())
    }

    pub fn histories(
        &self,
        c: &Connection,
        items: &mut [Row],
        aliases: &HashMap<String, usize>,
    ) -> Result<(), String> {
        let mut stmt = c
            .prepare(
                "SELECT revision,paper,decision,reason,stamp,created FROM desktop_screen_history
            WHERE study=?1 AND round=?2 ORDER BY revision",
            )
            .map_err(db)?;
        let mut records = stmt.query(params![self.study, self.round]).map_err(db)?;
        let keys = CredentialSnapshot::read();
        while let Some(v) = records.next().map_err(db)? {
            let seq: i64 = v.get(0).map_err(db)?;
            let id: String = v.get(1).map_err(db)?;
            let raw: String = v.get(2).map_err(db)?;
            let reason: String = v.get(3).map_err(db)?;
            let hash: String = v.get(4).map_err(db)?;
            if stamp((self.study, self.round, seq, &id, &raw, &reason)) != hash
                || keys.contains_key(&reason)
            {
                return Err("筛选决定已损坏或被隐藏。".into());
            }
            let decision = serde_json::from_str(&raw).map_err(|_| "筛选决定无效。")?;
            let row = &mut items[*aliases
                .get(&id)
                .ok_or("新标识将合并已审核论文，或历史来源已改变。请另建一轮筛选。")?];
            row.decision = decision;
            row.history.push(History {
                decision,
                reason,
                created: v.get(5).map_err(db)?,
            });
        }
        for item in items {
            item.history.reverse()
        }
        Ok(())
    }
}

pub(super) fn list(c: &Connection, study: i64) -> Result<Vec<Value>, String> {
    let mut q = c
        .prepare(
            "SELECT round,created FROM desktop_screen_rounds WHERE study=?1 ORDER BY round DESC",
        )
        .map_err(db)?;
    let mut r = q.query([study]).map_err(db)?;
    let mut result = vec![];
    while let Some(row) = r.next().map_err(db)? {
        let round = row.get(0).map_err(db)?;
        let data = Round::load(c, study, round)?;
        result.push(json!({"round":round,"include":data.include,"exclude":data.exclude,"created":row.get::<_,String>(1).map_err(db)?}));
    }
    Ok(result)
}
