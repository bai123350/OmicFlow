use super::{client, doi_url, json, record, Record, SearchPage, Source, LIMIT};
use reqwest::Url;
use serde_json::Value;

pub(crate) mod geo;

pub(crate) const SOURCES: &[Source] = &[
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
    Source {
        id: "geo",
        title: "NCBI GEO",
        description: "按公开主题查找基因表达和表观组学数据集，返回 GSE 系列编号和 NCBI GEO 记录页。仅查目录，不下载文件。",
    },
];

// The numbered DataCite API can address the first 10,000 raw records.
const DATACITE_PAGES: u32 = (10_000 / LIMIT) as u32;

pub(super) async fn search(
    source: &str,
    query: &str,
    page_index: u32,
) -> Result<SearchPage, String> {
    page(source, &fetch(source, query, page_index).await?, page_index)
}

fn page(source: &str, value: &Value, page_index: u32) -> Result<SearchPage, String> {
    let records = parse(source, value)?;
    let raw_count = rows(source, value)?.0.len();
    let total = value["meta"]["total"].as_u64();
    let mut result = SearchPage::from_batch(records, page_index, raw_count, total);
    result.has_more &= source == "datacite" && raw_count > 0 && page_index < DATACITE_PAGES - 1;
    Ok(result)
}

async fn fetch(source: &str, query: &str, page_index: u32) -> Result<Value, String> {
    if source == "geo" {
        return geo::fetch(query).await;
    }
    if source == "datacite" && page_index >= DATACITE_PAGES {
        return Err("已达到 DataCite 编号分页的上限。".into());
    }
    let client = client()?;
    let limit = LIMIT.to_string();
    let request = match source {
        "datacite" => client.get("https://api.datacite.org/dois").query(&[
            ("query", query),
            ("resource-type-id", "Dataset"),
            ("page[size]", limit.as_str()),
            ("page[number]", &(page_index + 1).to_string()),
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
    json(request).await
}

type Parser = fn(&Value) -> Option<Record>;

fn rows<'a>(source: &str, value: &'a Value) -> Result<(&'a [Value], Parser), String> {
    let (rows, parse_row): (&Value, Parser) = match source {
        "datacite" => (&value["data"], datacite_record),
        "zenodo" => (&value["hits"]["hits"], zenodo_record),
        "figshare" => (value, figshare_record),
        "dryad" => (&value["_embedded"]["stash:datasets"], dryad_record),
        "geo" => (value, geo::record),
        _ => return Err("未知的数据集来源。".into()),
    };
    if let Some(rows) = rows.as_array() {
        return Ok((rows, parse_row));
    }
    if source == "dryad" && rows.is_null() && value["total"].as_u64() == Some(0) {
        return Ok((&[], parse_row));
    }
    Err("数据集来源返回了无法识别的记录列表。".into())
}

fn parse(source: &str, value: &Value) -> Result<Vec<Record>, String> {
    let (rows, parse_row) = rows(source, value)?;
    Ok(rows.iter().filter_map(parse_row).take(LIMIT).collect())
}

#[cfg(test)]
tokio::task_local! {
    pub(crate) static DATASET_FIXTURE: fn(&str,&str)->Value;
}

pub(crate) struct DatasetPage {
    pub records: Vec<(Record, Metadata)>,
    pub omitted: usize,
}

#[derive(Default, serde::Serialize)]
pub(crate) struct Metadata {
    pub version: Option<String>,
    pub license: Option<String>,
    pub access: Option<String>,
    pub related: Vec<Relation>,
}

#[derive(serde::Serialize)]
pub(crate) struct Relation {
    pub relation: String,
    pub url: String,
}

pub(crate) async fn discover(source: &str, query: &str) -> Result<DatasetPage, String> {
    super::validate_public_query(query)?;
    #[cfg(test)]
    if let Ok(value) = DATASET_FIXTURE.try_with(|f| f(source, query)) {
        return details(source, &value);
    }
    details(source, &fetch(source, query, 0).await?)
}

fn details(source: &str, value: &Value) -> Result<DatasetPage, String> {
    let (rows, parse) = rows(source, value)?;
    let records: Vec<_> = rows
        .iter()
        .filter_map(|row| Some((parse(row)?, metadata(source, row))))
        .take(LIMIT)
        .collect();
    Ok(DatasetPage {
        omitted: rows.len().saturating_sub(records.len()),
        records,
    })
}

// Only project declared metadata. Repository landing pages, licenses and
// public metadata are not proof that the underlying files can be used.
fn metadata(source: &str, row: &Value) -> Metadata {
    let m = match source {
        "datacite" => &row["attributes"],
        "zenodo" => &row["metadata"],
        _ => row,
    };
    let label = |v: &Value| {
        v.as_str()
            .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
            .map(str::to_owned)
    };
    let version = label(&m["version"]).or_else(|| m["version"].as_u64().map(|n| n.to_string()));
    let license = match source {
        "datacite" => label(&m["rightsList"][0]["rightsIdentifier"])
            .or_else(|| label(&m["rightsList"][0]["rights"])),
        _ => label(&m["license"]["id"])
            .or_else(|| label(&m["license"]["name"]))
            .or_else(|| label(&m["license"])),
    };
    let access = match source {
        "zenodo" => label(&m["access_right"]).or_else(|| label(&row["access"]["files"])),
        "figshare" if row["is_embargoed"] == true => Some("embargoed".into()),
        _ => None,
    };
    let related = m["relatedIdentifiers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            if r["relatedIdentifierType"] != "DOI" {
                return None;
            }
            Some(Relation {
                relation: label(&r["relationType"])?,
                url: doi_url(r["relatedIdentifier"].as_str()?)?,
            })
        })
        .take(12)
        .collect();
    Metadata {
        version,
        license,
        access,
        related,
    }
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
    fn datacite_paging_tracks_unfiltered_rows_and_caps_the_last_page() {
        assert!(super::super::supports_paging(&SOURCES[0]));
        let data = json!({"meta":{"total":6},"data":[{"id":"invalid"}]});
        let first = page("datacite", &data, 0).unwrap();
        assert!(first.records.is_empty() && first.has_more);
        assert_eq!(first.total, Some(6));
        assert!(!page("datacite", &data, 1).unwrap().has_more);
        let many = json!({"meta":{"total":10001},"data":[{"id":"invalid"}]});
        assert!(
            !page("datacite", &many, DATACITE_PAGES - 1)
                .unwrap()
                .has_more
        );
        assert!(
            !page("datacite", &json!({"data":[], "meta":{"total":99}}), 0)
                .unwrap()
                .has_more
        );
        assert!(
            !page("zenodo", &json!({"hits":{"hits":[]}}), 0)
                .unwrap()
                .has_more
        );
    }

    #[test]
    fn discovery_limits_relationships_to_present_valid_dois_and_preserves_access_gaps() {
        let data = json!({"data":[{"id":"10.1234/sample","attributes":{
            "types":{"resourceTypeGeneral":"Dataset"},"titles":[{"title":"A"}],"version":"v2",
            "rightsList":[{"rightsIdentifier":"cc-by-4.0"}],
            "relatedIdentifiers":[{"relatedIdentifierType":"DOI","relationType":"IsSupplementTo","relatedIdentifier":"10.1234/one"},
             {"relatedIdentifierType":"DOI","relationType":"IsSupplementTo","relatedIdentifier":"https://invalid.example"}]
        }},{"id":"broken"}]});
        let result = details("datacite", &data).unwrap();
        let info = &result.records[0].1;
        assert_eq!(info.related.len(), 1);
        assert_eq!(info.version.as_deref(), Some("v2"));
        assert_eq!(info.license.as_deref(), Some("cc-by-4.0"));
        assert!(info.access.is_none());
        assert_eq!(result.omitted, 1);
        let info = metadata(
            "zenodo",
            &json!({"metadata":{"version":"3","access_right":"restricted"}}),
        );
        assert_eq!(info.access.as_deref(), Some("restricted"));
        for source in ["datacite", "zenodo", "dryad", "figshare"] {
            assert!(details(source, &json!({"error":"bad"})).is_err());
        }
    }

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
