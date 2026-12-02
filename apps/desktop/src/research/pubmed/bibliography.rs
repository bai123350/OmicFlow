use super::plain_text;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MAX_AUTHORS: usize = 6;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub(crate) struct BibliographicMetadata {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub authors_truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publication_date: Option<String>,
}

impl BibliographicMetadata {
    pub(super) fn from_article(row: &Value) -> Self {
        let author_list = row["authors"].as_array();
        let mut names = author_list.into_iter().flatten().filter_map(author_name);
        let authors = names.by_ref().take(MAX_AUTHORS).collect();
        let authors_truncated = names.next().is_some();
        let last_author = if authors_truncated {
            author_list
                .and_then(|list| list.last())
                .and_then(author_name)
        } else {
            None
        };
        Self {
            authors,
            authors_truncated,
            last_author,
            journal: field(&row["journal"], "title", 200)
                .or_else(|| field(&row["journal"], "iso_abbreviation", 100)),
            publication_date: publication_date(&row["publication_date"]),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.authors.is_empty() && self.journal.is_none() && self.publication_date.is_none()
    }

    pub(crate) fn fill_missing(&mut self, other: &Self) {
        if self.authors.is_empty() {
            self.authors.clone_from(&other.authors);
            self.authors_truncated = other.authors_truncated;
            self.last_author.clone_from(&other.last_author);
        } else if self.authors_truncated
            && self.last_author.is_none()
            && other.authors_truncated
            && self.authors == other.authors
        {
            self.last_author.clone_from(&other.last_author);
        }
        if self.journal.is_none() {
            self.journal.clone_from(&other.journal);
        }
        if self.publication_date.is_none() {
            self.publication_date.clone_from(&other.publication_date);
        }
    }

    pub(crate) fn display(&self) -> String {
        let mut fields = Vec::new();
        if !self.authors.is_empty() {
            let more = if self.authors_truncated { " 等" } else { "" };
            fields.push(format!("作者 {}{more}", self.authors.join("、")));
            if let Some(last) = &self.last_author {
                fields.push(format!("末位作者 {last}"));
            }
        }
        if let Some(journal) = &self.journal {
            fields.push(format!("期刊 {journal}"));
        }
        if let Some(date) = &self.publication_date {
            fields.push(format!("发表日期 {date}"));
        }
        fields.join(" · ")
    }
}

fn field(object: &Value, key: &str, limit: usize) -> Option<String> {
    let text = plain_text(object[key].as_str()?, limit);
    (!text.is_empty()).then_some(text)
}

fn author_name(author: &Value) -> Option<String> {
    if let Some(group) = field(author, "collective_name", 140) {
        return Some(group);
    }
    let given = field(author, "fore_name", 70).or_else(|| field(author, "initials", 30));
    let family = field(author, "last_name", 70);
    match (given, family) {
        (Some(given), Some(family)) => Some(format!("{given} {family}")),
        (name, None) | (None, name) => name,
    }
}

fn publication_date(date: &Value) -> Option<String> {
    // PubMed can store a range such as "2016 Jan-Feb" as free text. The
    // connector also exposes its first year, which would lose the range.
    if let Some(free_text) = field(date, "medline_date", 100) {
        return Some(free_text);
    }
    let mut label = field(date, "year", 4).filter(|year| {
        year.len() == 4 && year != "0000" && year.bytes().all(|b| b.is_ascii_digit())
    })?;
    if let Some(month) = field(date, "month", 30) {
        label.push_str(&format!(" {month}"));
        if let Some(day) = field(date, "day", 8) {
            label.push_str(&format!(" {day}"));
        }
    } else if let Some(season) = field(date, "season", 40) {
        label.push_str(&format!(" {season}"));
    }
    Some(label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizes_only_observed_bibliographic_fields() {
        let metadata = BibliographicMetadata::from_article(&json!({
            "authors": [
                {"last_name":"Zhu","fore_name":"Shuhui","initials":"S","affiliations":["Lab"]},
                {"initials":"D","last_name":"Smith"},
                {"collective_name":"<b>Study Group</b>"},
                {"affiliations":["Not an author name"]}
            ],
            "journal":{"title":"Faraday discussions","iso_abbreviation":"Faraday Discuss"},
            "publication_date":{"year":"2021","month":"Mar","day":"01"},
            "electronic_publication_date":{"year":"2020","month":"11","day":"26"}
        }));
        assert_eq!(
            serde_json::to_value(&metadata).unwrap(),
            json!({
                "authors":["Shuhui Zhu","D Smith","Study Group"],
                "journal":"Faraday discussions","publication_date":"2021 Mar 01"
            })
        );
        assert_eq!(metadata.display(),
            "作者 Shuhui Zhu、D Smith、Study Group · 期刊 Faraday discussions · 发表日期 2021 Mar 01");
        let empty = BibliographicMetadata::from_article(&json!({
            "authors":[{}, {"affiliations":["Lab"]}], "journal":{"title":" "},
            "publication_date":{"year":"2022?","month":"Feb"}, "title":"Article from 2022"
        }));
        assert!(empty.is_empty() && empty.display().is_empty());
        assert_eq!(serde_json::to_value(empty).unwrap(), json!({}));
    }

    #[test]
    fn preserves_seasons_date_ranges_and_partial_dates() {
        for (date, expected) in [
            (json!({"year":"2021"}), "2021"),
            (json!({"year":"2021","month":"11"}), "2021 11"),
            (json!({"year":"2021","season":"Winter"}), "2021 Winter"),
            (
                json!({"year":"2016","medline_date":"2016 Jan-Feb"}),
                "2016 Jan-Feb",
            ),
        ] {
            let row =
                json!({"journal":{"iso_abbreviation":"Faraday Discuss"},"publication_date":date});
            let metadata = BibliographicMetadata::from_article(&row);
            assert_eq!(metadata.publication_date.as_deref(), Some(expected));
            assert_eq!(metadata.journal.as_deref(), Some("Faraday Discuss"));
        }
    }

    #[test]
    fn bounded_author_lists_keep_only_a_verified_final_author_on_merge() {
        let author = |i: usize| json!({"last_name":format!("Author {i}")});
        let mut authors: Vec<_> = (1..=MAX_AUTHORS).map(author).collect();
        let from_authors =
            |names: &[Value]| BibliographicMetadata::from_article(&json!({"authors":names}));
        let complete = from_authors(&authors);
        assert!(!complete.authors_truncated);
        authors.extend([author(7), author(8)]);
        let long = from_authors(&authors);
        assert_eq!(long.authors, complete.authors);
        assert!(long.authors_truncated && long.display().contains("末位作者 Author 8"));
        assert_eq!(long.last_author.as_deref(), Some("Author 8"));
        authors.push(json!({"affiliations":["No usable final name"]}));
        let mut partial = from_authors(&authors);
        assert!(partial.authors_truncated && partial.last_author.is_none());
        let mut missing = BibliographicMetadata::default();
        missing.fill_missing(&long);
        assert_eq!(missing, long);
        partial.fill_missing(&long);
        assert_eq!(partial, long);
        let mut previous = BibliographicMetadata::from_article(
            &json!({"authors":[author(1)],"journal":{"title":"Original"}}),
        );
        let supplement = BibliographicMetadata {
            journal: Some("Other".into()),
            publication_date: Some("2021".into()),
            ..long
        };
        previous.fill_missing(&supplement);
        assert_eq!(
            serde_json::to_value(previous).unwrap(),
            json!({
                "authors":["Author 1"],"journal":"Original","publication_date":"2021"
            })
        );
    }
}
