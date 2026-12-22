//! Public Series metadata only. https://www.ncbi.nlm.nih.gov/geo/info/geo_paccess.html
use super::{client, json, Record, LIMIT};
use reqwest::RequestBuilder;
use serde_json::Value;
use std::time::Duration;
use tokio::{sync::Mutex, time::Instant};

const PAGE: &str = "https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=";
const BAD_SEARCH: &str = "NCBI GEO 返回的检索编号列表无效。";
const BAD_SUMMARY: &str = "NCBI GEO 返回的题录与检索编号不一致。";

async fn request(request: RequestBuilder) -> Result<Value, String> {
    // Count both E-utilities calls against the same three-requests-per-second limit.
    static NEXT: Mutex<Option<Instant>> = Mutex::const_new(None);
    let _permit = super::super::wait_for_slot(&NEXT, Duration::from_millis(350)).await;
    json(request.query(&[("db", "gds"), ("retmode", "json"), ("tool", "OmicFlow")])).await
}

pub(super) async fn fetch(query: &str) -> Result<Value, String> {
    let http = client()?;
    let accession = requested_series(query);
    let term = match &accession {
        Some(id) => format!("{id}[ACCN] AND GSE[ETYP]"),
        None => format!("({query}) AND GSE[ETYP]"),
    };
    let search = request(
        http.get("https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esearch.fcgi")
            .query(&[("term", term), ("retmax", LIMIT.to_string())]),
    )
    .await?;
    let ids = search_ids(&search)?;
    if ids.is_empty() {
        return Ok(Value::Array(Vec::new()));
    }
    let summary = request(
        http.get("https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esummary.fcgi")
            .query(&[("id", ids.join(","))]),
    )
    .await?;
    ordered_rows(summary, &ids, accession.as_deref())
}

fn valid_number(id: &str) -> bool {
    (1..=9).contains(&id.len()) && !id.starts_with('0') && id.bytes().all(|b| b.is_ascii_digit())
}

fn has_error(value: &Value) -> bool {
    value.get("error").is_some() || value.get("ERROR").is_some()
}

fn search_ids(value: &Value) -> Result<Vec<&str>, String> {
    let result = &value["esearchresult"];
    let count = result["count"]
        .as_str()
        .and_then(|s| s.parse::<usize>().ok())
        .ok_or(BAD_SEARCH)?;
    let list = result["idlist"].as_array().ok_or(BAD_SEARCH)?;
    if has_error(value) || has_error(result) || list.len() != count.min(LIMIT) {
        return Err(BAD_SEARCH.into());
    }
    // An unmatched term can produce both count=0 and phrasesnotfound.
    if let Some(errors) = result.get("errorlist") {
        for (key, items) in errors.as_object().ok_or(BAD_SEARCH)? {
            if (count != 0 || key != "phrasesnotfound")
                && !items.as_array().ok_or(BAD_SEARCH)?.is_empty()
            {
                return Err(BAD_SEARCH.into());
            }
        }
    }
    let mut ids = Vec::with_capacity(list.len());
    for item in list {
        let id = item.as_str().ok_or(BAD_SEARCH)?;
        if !valid_number(id) || ids.contains(&id) {
            return Err(BAD_SEARCH.into());
        }
        ids.push(id);
    }
    Ok(ids)
}

fn ordered_rows(mut value: Value, ids: &[&str], requested: Option<&str>) -> Result<Value, String> {
    let result = &value["result"];
    let returned = result["uids"].as_array().ok_or(BAD_SUMMARY)?;
    if has_error(&value)
        || has_error(result)
        || returned.len() != ids.len()
        || !ids.iter().all(|id| returned.iter().any(|uid| uid == *id))
    {
        return Err(BAD_SUMMARY.into());
    }
    let mut rows = Vec::with_capacity(ids.len());
    for &id in ids {
        let row = &mut value["result"][id];
        if row["uid"] != id || has_error(row) {
            return Err(BAD_SUMMARY.into());
        }
        rows.push(row.take());
    }
    if requested.is_some_and(|id| rows.len() != 1 || rows[0]["accession"] != id) {
        return Err("NCBI GEO 返回的系列编号与指定的 GSE 编号不一致。".into());
    }
    Ok(Value::Array(rows))
}

fn series(id: &str) -> Option<&str> {
    valid_number(id.strip_prefix("GSE")?).then_some(id)
}

pub(crate) fn requested_series(query: &str) -> Option<String> {
    let value = query.trim().to_ascii_uppercase();
    series(&value)?;
    Some(value)
}

pub(crate) fn accession(url: &str) -> Option<&str> {
    series(url.strip_prefix(PAGE)?)
}

pub(super) fn record(row: &Value) -> Option<Record> {
    let id = series(row["accession"].as_str()?)?;
    if row.get("entrytype").is_some_and(|v| v != "GSE")
        || row.get("gse").is_some_and(|v| v != &id[3..])
        || has_error(row)
    {
        return None;
    }
    let mut details = Vec::new();
    if let Some(taxon) = row["taxon"].as_str().filter(|s| !s.is_empty()) {
        details.push(taxon.to_owned());
    }
    if let Some(samples) = row["n_samples"].as_u64() {
        details.push(format!("{samples} 个样本"));
    }
    if let Some(date) = row["pdat"].as_str().filter(|s| !s.is_empty()) {
        details.push(date.to_owned());
    }
    let mut record = super::record(
        id,
        row["title"].as_str()?,
        &format!("{PAGE}{id}"),
        Some(&details.join(" · ")),
    )?;
    record.title = format!("{id} · {}", record.title)
        .chars()
        .take(500)
        .collect();
    Some(record)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn search_distinguishes_no_matches_from_errors_and_invalid_ids() {
        let empty = json!({"esearchresult":{"count":"0","idlist":[],
            "errorlist":{"phrasesnotfound":["unknown"],"fieldsnotfound":[]}}});
        assert!(search_ids(&empty).unwrap().is_empty());
        for bad in [
            json!({"error":"rate limit"}),
            json!({"esearchresult":{"count":"0","idlist":[],"ERROR":"invalid query"}}),
            json!({"esearchresult":{"count":"0","idlist":[],"error":"unavailable"}}),
            json!({"esearchresult":{"count":"0","idlist":[],"errorlist":{"fieldsnotfound":["bad"]}}}),
            json!({"esearchresult":{"count":"1","idlist":[]}}),
            json!({"esearchresult":{"count":"1","idlist":["1,2"]}}),
            json!({"esearchresult":{"count":"2","idlist":["1","1"]}}),
            json!({"esearchresult":{"count":"6","idlist":["1","2","3","4","5","6"]}}),
        ] {
            assert!(search_ids(&bad).is_err());
        }
    }

    #[test]
    fn summaries_must_match_the_search_and_keep_its_order() {
        let search = json!({"esearchresult":{"count":"2","idlist":["2","1"]}});
        let ids = search_ids(&search).unwrap();
        let response = json!({"result":{"uids":["1","2"],"1":{"uid":"1"},"2":{"uid":"2"}}});
        let rows = ordered_rows(response, &ids, None).unwrap();
        assert_eq!(rows, json!([{"uid":"2"},{"uid":"1"}]));
        for bad in [
            json!({"error":"unavailable"}),
            json!({"result":{"uids":["1","1"],"1":{"uid":"1"},"2":{"uid":"2"}}}),
            json!({"result":{"uids":["1","2"],"1":{"uid":"1"}}}),
            json!({"result":{"uids":["1","2"],"1":{"uid":"3"},"2":{"uid":"2"}}}),
            json!({"result":{"uids":["1","2"],"1":{"uid":"1","error":"gone"},"2":{"uid":"2"}}}),
        ] {
            assert!(ordered_rows(bad, &ids, None).is_err());
        }
    }

    #[test]
    fn a_matching_uid_does_not_authorize_an_unrelated_accession() {
        let row = json!({"result":{"uids":["1"],"1":{"uid":"1","accession":"GSE100"}}});
        assert!(ordered_rows(row.clone(), &["1"], Some("GSE101")).is_err());
        assert!(ordered_rows(row, &["1"], Some("GSE100")).is_ok());
    }

    #[test]
    fn series_uses_only_the_official_page_and_catalog_metadata() {
        let row = json!({"uid":"200000100","accession":"GSE100","entrytype":"GSE","gse":"100",
            "title":"<i>Example</i> study","taxon":"Yeast","n_samples":4,"pdat":"2002/11/25",
            "ftplink":"https://other.example/files","url":"https://other.example/detail"});
        let entry = record(&row).unwrap();
        assert_eq!(entry.id, "GSE100");
        assert_eq!(entry.title, "GSE100 · Example study");
        assert_eq!(
            entry.detail.as_deref(),
            Some("Yeast · 4 个样本 · 2002/11/25")
        );
        assert_eq!(
            entry.url,
            "https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE100"
        );
        assert_eq!(accession(&entry.url), Some(entry.id.as_str()));
        assert!(record(&json!({"accession":"GSE1","title":"<script>x</script>"})).is_none());
        assert!(record(&json!({"accession":"GSE1","title":"T","entrytype":"GPL"})).is_none());
        assert!(record(&json!({"accession":"GSE1","title":"T","gse":"2"})).is_none());
    }

    #[test]
    fn only_canonical_series_accessions_round_trip() {
        assert_eq!(requested_series("gse100").as_deref(), Some("GSE100"));
        assert!(requested_series("GSE100 or GSE101").is_none());
        for bad in [
            "GDS1",
            "GSM1",
            "GPL1",
            "gse1",
            "GSE",
            "GSE0",
            "GSE01",
            "GSE１",
            "GSE+1",
            "GSE1234567890",
            "GSE1 ",
            "GSE1/",
            "GSE1#top",
            "GSE1&acc=GSE2",
            "GSE%31",
        ] {
            assert!(record(&json!({"accession":bad,"title":"Study"})).is_none());
            assert!(accession(&format!("{PAGE}{bad}")).is_none());
        }
        for bad in [
            "http://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE1",
            "https://www.ncbi.nlm.nih.gov@other.example/geo/query/acc.cgi?acc=GSE1",
            "https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?view=brief&acc=GSE1",
        ] {
            assert!(accession(bad).is_none());
        }
    }
}
