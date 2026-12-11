use super::{valid_pmid, PublicationYears, Query, SearchPages};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Committed public search state. The MCP session and its unselected abstracts
/// stay transient; selected evidence belongs to the conversation receipt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SearchCursor {
    original_query: String,
    sent_query: String,
    #[serde(default)]
    reformulated: bool,
    #[serde(default)]
    publication_years: PublicationYears,
    offset: u64,
    seen_pmids: Vec<String>,
    finished: bool,
    include_abstracts: bool,
}

impl SearchCursor {
    pub(crate) fn query(&self) -> &str {
        &self.original_query
    }

    pub(crate) fn offset(&self) -> u64 {
        self.offset
    }

    pub(crate) fn has_more(&self) -> bool {
        !self.finished
    }
}

impl SearchPages<'_> {
    pub(crate) fn cursor(&self) -> SearchCursor {
        let mut seen_pmids: Vec<_> = self.seen.iter().cloned().collect();
        seen_pmids.sort_unstable();
        SearchCursor {
            original_query: self.query.original().into(),
            sent_query: self.query.terms.to_string(),
            reformulated: self.query.reformulated,
            publication_years: self.publication_years,
            offset: self.offset,
            seen_pmids,
            finished: self.finished,
            include_abstracts: self.can_read_abstracts(),
        }
    }
}

impl SearchPages<'static> {
    /// Restrict abstract lookups to PMIDs actually returned by these searches.
    /// This view is exhausted and is never used as a query's pagination cursor.
    pub(crate) fn abstract_reader<'a>(
        cursors: impl IntoIterator<Item = &'a SearchCursor>,
    ) -> Result<Option<Self>, String> {
        let mut cursors = cursors.into_iter();
        let Some(first) = cursors.next() else {
            return Ok(None);
        };
        let mut reader = Self::resume(first)?;
        for cursor in cursors {
            let page = Self::resume(cursor)?;
            if page.publication_years != reader.publication_years {
                return Err("各分题 PMID 的发表时间范围不一致。".into());
            }
            reader.seen.extend(page.seen);
        }
        reader.offset = reader.seen.len() as u64;
        reader.finished = true;
        reader.enable_abstracts();
        Ok(Some(reader))
    }

    pub(crate) fn resume(cursor: &SearchCursor) -> Result<Self, String> {
        let mut query = Query::new(cursor.query())?;
        if cursor.reformulated {
            query.replace_terms(cursor.sent_query.clone())?;
        } else if query.terms != cursor.sent_query {
            // An older client may have sent the original topic verbatim before
            // a local alias existed. The saved offset belongs to that query.
            if cursor.sent_query != query.original() {
                return Err("PubMed 检索式已变更，请重新发起检索。".into());
            }
            if cursor.offset > 0 || cursor.finished {
                query.terms = cursor.sent_query.clone().into();
            }
        }
        let seen: HashSet<String> = cursor.seen_pmids.iter().cloned().collect();
        if seen.len() != cursor.seen_pmids.len()
            || seen.len() as u64 > cursor.offset
            || (cursor.offset > 0 && seen.is_empty())
            || seen.iter().any(|id| !valid_pmid(id))
        {
            return Err("保存的 PubMed 检索位置与已取得的 PMID 不一致。".into());
        }
        Ok(Self {
            query: query.into_owned(),
            publication_years: cursor.publication_years.validate()?,
            offset: cursor.offset,
            seen,
            finished: cursor.finished,
            abstracts: cursor.include_abstracts.then(HashMap::new),
            selectable_abstracts: cursor.include_abstracts,
        })
    }
}
