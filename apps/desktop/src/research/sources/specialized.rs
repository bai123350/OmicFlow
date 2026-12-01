use super::{client, doi_url, json, record, Record, Source, LIMIT};
use reqwest::{RequestBuilder, Url};
use serde_json::Value;

pub(super) const SOURCES: &[Source] = &[Source {
    id: "doaj",
    title: "DOAJ",
    description: "检索收录在 DOAJ 开放获取期刊中的论文题录。适合限定来源为纯开放获取期刊的检索。",
}];

pub(super) async fn search(source: &str, query: &str) -> Result<Vec<Record>, String> {
    let limit = LIMIT.to_string();
    let http = client()?;
    let (request, parse): (RequestBuilder, fn(&Value) -> Result<Vec<Record>, String>) = match source
    {
        "doaj" => {
            let mut url = Url::parse("https://doaj.org/api/v4/search/articles/")
                .map_err(|_| "DOAJ 检索地址无效。")?;
            // Use a quoted literal query and keep it inside the assigned path segment.
            let literal = format!("\"{}\"", query.replace('\\', "\\\\").replace('"', "\\\""));
            url.path_segments_mut()
                .map_err(|_| "DOAJ 检索地址无效。")?
                .pop_if_empty()
                .push(&literal);
            (http.get(url).query(&[("pageSize", limit.as_str())]), doaj)
        }
        _ => return Err("未知的专业科研来源。".into()),
    };
    parse(&json(request).await?)
}

fn reports(
    payload: &Value,
    parse: fn(&Value) -> Option<Record>,
    shape_error: &str,
) -> Result<Vec<Record>, String> {
    Ok(payload["results"]
        .as_array()
        .ok_or(shape_error)?
        .iter()
        .filter_map(parse)
        .take(LIMIT)
        .collect())
}

fn joined_detail(first: Option<&str>, second: Option<&str>) -> String {
    [first, second]
        .into_iter()
        .flatten()
        .filter(|part| !part.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

fn doaj(payload: &Value) -> Result<Vec<Record>, String> {
    reports(
        payload,
        |row| {
            let id = row["id"]
                .as_str()
                .filter(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))?;
            let citation = &row["bibjson"];
            let doi = citation["identifier"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|id| {
                    id["type"]
                        .as_str()
                        .is_some_and(|kind| kind.eq_ignore_ascii_case("doi"))
                })
                .filter_map(|id| id["id"].as_str())
                .find_map(doi_url);
            let url = doi.unwrap_or_else(|| format!("https://doaj.org/article/{id}"));
            let detail = joined_detail(
                citation["journal"]["title"].as_str(),
                citation["year"].as_str(),
            );
            record(id, citation["title"].as_str()?, &url, Some(&detail))
        },
        "DOAJ 响应缺少论文列表。",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn specialized_doaj_returns_doi_and_retains_records_without_one() {
        let data = json!({"results":[
            {"id":"0123456789abcdef0123456789abcdef","bibjson":{
                "title":"<b>Galaxy survey</b>","identifier":[
                    {"type":"eissn","id":"1234-5678"},{"type":"doi","id":"10.1234/survey"}
                ],"journal":{"title":"Observations"},"year":"2026"
            }},
            {"id":"1123456789abcdef0123456789abcdef","bibjson":{"title":"A second survey"}},
            {"id":"../not-a-record","bibjson":{"title":"Unsafe ID"}}
        ]});
        let rows = doaj(&data).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].title, "Galaxy survey");
        assert_eq!(rows[0].url, "https://doi.org/10.1234/survey");
        assert_eq!(rows[0].detail.as_deref(), Some("Observations · 2026"));
        assert_eq!(
            rows[1].url,
            "https://doaj.org/article/1123456789abcdef0123456789abcdef"
        );
        assert!(doaj(&json!({"results":[]})).unwrap().is_empty());
        assert!(doaj(&json!({})).is_err());
    }
}
