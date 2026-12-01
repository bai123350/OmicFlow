use super::{client, doi_url, json, record, Record, Source, LIMIT};
use reqwest::Url;
use serde_json::Value;

pub(super) const SOURCES: &[Source] = &[
    Source {
        id: "datacite",
        title: "DataCite",
        description: "按公开主题跨仓储查找带 DOI 的数据集题录。",
    },
    Source {
        id: "zenodo",
        title: "Zenodo",
        description: "检索 Zenodo 已发表的数据集和可引用的归档记录。",
    },
    Source {
        id: "figshare",
        title: "Figshare",
        description: "检索 Figshare 的公开数据集及其 DOI 或记录页。",
    },
    Source {
        id: "dryad",
        title: "Dryad",
        description: "查找 Dryad 已发表的数据集及其可引用的 DOI。",
    },
];

pub(super) async fn search(source: &str, query: &str) -> Result<Vec<Record>, String> {
    let client = client()?;
    let limit = LIMIT.to_string();
    let request = match source {
        "datacite" => client.get("https://api.datacite.org/dois").query(&[
            ("query", query),
            ("resource-type-id", "Dataset"),
            ("page[size]", limit.as_str()),
        ]),
        "zenodo" => client.get("https://zenodo.org/api/records").query(&[
            ("q", query),
            ("type", "dataset"),
            ("size", limit.as_str()),
        ]),
        // Figshare takes public search parameters in a POST without modifying records.
        "figshare" => client
            .post("https://api.figshare.com/v2/articles/search")
            .json(&serde_json::json!({"search_for": query, "item_type": 3, "page_size": LIMIT})),
        "dryad" => client
            .get("https://datadryad.org/api/v2/search")
            .query(&[("q", query), ("per_page", limit.as_str())]),
        _ => return Err("未知的数据集来源。".into()),
    };
    parse(source, &json(request).await?)
}

fn parse(source: &str, value: &Value) -> Result<Vec<Record>, String> {
    let (rows, parse_row): (&Value, fn(&Value) -> Option<Record>) = match source {
        "datacite" => (&value["data"], datacite_record),
        "zenodo" => (&value["hits"]["hits"], zenodo_record),
        "figshare" => (value, figshare_record),
        "dryad" => (&value["_embedded"]["stash:datasets"], dryad_record),
        _ => return Err("未知的数据集来源。".into()),
    };
    if let Some(rows) = rows.as_array() {
        return Ok(rows.iter().filter_map(parse_row).take(LIMIT).collect());
    }
    if source == "dryad" && rows.is_null() && value["total"].as_u64() == Some(0) {
        return Ok(Vec::new());
    }
    Err("数据集来源返回了无法识别的记录列表。".into())
}

fn datacite_record(row: &Value) -> Option<Record> {
    let attributes = &row["attributes"];
    if attributes["types"]["resourceTypeGeneral"].as_str()? != "Dataset" {
        return None;
    }
    let doi = attributes["doi"].as_str().or_else(|| row["id"].as_str())?;
    let url = doi_url(doi)?;
    let titles = attributes["titles"].as_array()?;
    let title = titles
        .iter()
        .filter(|item| item["titleType"].is_null())
        .chain(titles)
        .filter_map(|item| item["title"].as_str())
        .find(|title| !title.trim().is_empty())?;
    let year = attributes["publicationYear"]
        .as_u64()
        .map(|year| year.to_string());
    record(doi, title, &url, year.as_deref())
}

fn numeric_id(id: &Value) -> Option<String> {
    let id = id.as_u64().or_else(|| {
        let raw = id.as_str()?;
        if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        raw.parse().ok()
    })?;
    (id > 0).then(|| id.to_string())
}

fn zenodo_record(row: &Value) -> Option<Record> {
    let metadata = &row["metadata"];
    if metadata["resource_type"]["type"].as_str()? != "dataset" {
        return None;
    }
    let title = metadata["title"].as_str()?;
    let detail = metadata["publication_date"].as_str();
    if let Some((id, url)) = row["doi"]
        .as_str()
        .or_else(|| metadata["doi"].as_str())
        .and_then(|doi| doi_url(doi).map(|url| (doi, url)))
    {
        return record(id, title, &url, detail);
    }
    let id = numeric_id(&row["id"])?;
    record(
        &id,
        title,
        &format!("https://zenodo.org/records/{id}"),
        detail,
    )
}

fn figshare_record(row: &Value) -> Option<Record> {
    if row["defined_type"].as_u64()? != 3 {
        return None;
    }
    let title = row["title"].as_str()?;
    let detail = row["published_date"].as_str();
    if let Some((id, url)) = row["doi"]
        .as_str()
        .and_then(|doi| doi_url(doi).map(|url| (doi, url)))
    {
        return record(id, title, &url, detail);
    }
    let id = numeric_id(&row["id"])?;
    let url = Url::parse(row["url_public_html"].as_str()?).ok()?;
    if url.scheme() != "https"
        || url.host_str() != Some("figshare.com")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let mut path = url.path_segments()?;
    if path.next() != Some("articles") || path.next_back() != Some(id.as_str()) {
        return None;
    }
    record(&id, title, url.as_str(), detail)
}

fn dryad_record(row: &Value) -> Option<Record> {
    let identifier = row["identifier"].as_str()?;
    let doi = identifier.strip_prefix("doi:").unwrap_or(identifier);
    let url = doi_url(doi)?;
    record(
        doi,
        row["title"].as_str()?,
        &url,
        row["publicationDate"].as_str(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn public_dataset_records_use_stable_repository_identifiers() {
        let datacite = json!({"data":[{
            "id":"10.1234/record",
            "attributes":{
                "titles":[{"title":"Graph experiment data"}],
                "types":{"resourceTypeGeneral":"Dataset"},
                "publicationYear":2025,
                "url":"https://untrusted.example/redirect"
            }
        }]});
        let zenodo = json!({"hits":{"hits":[{
            "id":25,
            "metadata":{
                "title":"Benchmark results",
                "resource_type":{"type":"dataset"},
                "publication_date":"2025-05-01"
            },
            "links":{"html":"https://untrusted.example/"}
        }]}});
        let figshare = json!([{
            "id":42,"title":"Classification data","defined_type":3,
            "url_public_html":"https://figshare.com/articles/dataset/classification/42"
        }]);
        let dryad = json!({"total":1,"_embedded":{"stash:datasets":[{
            "identifier":"doi:10.5061/dryad.fixture",
            "title":"Field observations"
        }]}});
        for (site, value, expected_id, expected_url) in [
            (
                "datacite",
                datacite,
                "10.1234/record",
                "https://doi.org/10.1234/record",
            ),
            ("zenodo", zenodo, "25", "https://zenodo.org/records/25"),
            (
                "figshare",
                figshare,
                "42",
                "https://figshare.com/articles/dataset/classification/42",
            ),
            (
                "dryad",
                dryad,
                "10.5061/dryad.fixture",
                "https://doi.org/10.5061/dryad.fixture",
            ),
        ] {
            let records = parse(site, &value).unwrap();
            assert_eq!(records.len(), 1, "{site}");
            assert_eq!(records[0].id, expected_id);
            assert_eq!(records[0].url, expected_url);
        }
    }

    #[test]
    fn filters_malformed_ids_and_non_dataset_results() {
        let values = json!([
            {"id":42,"title":"Wrong DOI and host","defined_type":3,
                "doi":"https://untrusted.example/","url_public_html":"https://figshare.com.other.test/articles/dataset/demo/42"},
            {"id":43,"title":"Wrong ID in link","defined_type":3,
                "url_public_html":"https://figshare.com/articles/dataset/demo/44"},
            {"id":44,"title":"Paper","defined_type":6,"doi":"10.1234/valid"}
        ]);
        assert!(parse("figshare", &values).unwrap().is_empty());
        assert!(parse("zenodo", &json!({"message":"error"})).is_err());
        assert!(parse("dryad", &json!({"total":0})).unwrap().is_empty());
    }
}
