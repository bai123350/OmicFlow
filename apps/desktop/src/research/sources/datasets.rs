use super::{client, doi_url, json, record, Record, Source, LIMIT};
use serde_json::Value;

pub(super) const SOURCES: &[Source] = &[Source {
    id: "datacite",
    title: "DataCite",
    description: "按公开主题跨仓储查找带 DOI 的数据集题录。",
}];

pub(super) async fn search(source: &str, query: &str) -> Result<Vec<Record>, String> {
    let client = client()?;
    let limit = LIMIT.to_string();
    let request = match source {
        "datacite" => client.get("https://api.datacite.org/dois").query(&[
            ("query", query),
            ("resource-type-id", "Dataset"),
            ("page[size]", limit.as_str()),
        ]),
        _ => return Err("未知的数据集来源。".into()),
    };
    parse(source, &json(request).await?)
}

fn parse(source: &str, value: &Value) -> Result<Vec<Record>, String> {
    let (rows, parse_row): (&Value, fn(&Value) -> Option<Record>) = match source {
        "datacite" => (&value["data"], datacite_record),
        _ => return Err("未知的数据集来源。".into()),
    };
    if let Some(rows) = rows.as_array() {
        return Ok(rows.iter().filter_map(parse_row).take(LIMIT).collect());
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
        for (site, value, expected_id, expected_url) in [(
            "datacite",
            datacite,
            "10.1234/record",
            "https://doi.org/10.1234/record",
        )] {
            let records = parse(site, &value).unwrap();
            assert_eq!(records.len(), 1, "{site}");
            assert_eq!(records[0].id, expected_id);
            assert_eq!(records[0].url, expected_url);
        }
    }
}
