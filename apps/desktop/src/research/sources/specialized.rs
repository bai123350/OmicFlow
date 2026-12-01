use super::{client, doi_url, json, record, Record, Source, LIMIT};
use reqwest::{RequestBuilder, Url};
use serde_json::Value;

pub(super) const SOURCES: &[Source] = &[
    Source {
        id: "doaj",
        title: "DOAJ",
        description:
            "检索收录在 DOAJ 开放获取期刊中的论文题录。适合限定来源为纯开放获取期刊的检索。",
    },
    Source {
        id: "nasa-ntrs",
        title: "NASA NTRS",
        description: "检索 NASA 公开科研报告、会议文献及地球与空间科学题录。可回查报告编号。",
    },
];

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
        "nasa-ntrs" => (
            http.get("https://ntrs.nasa.gov/api/citations/search")
                .query(&[("q", query), ("page.size", limit.as_str())]),
            ntrs,
        ),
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

fn ntrs(payload: &Value) -> Result<Vec<Record>, String> {
    reports(
        payload,
        |row| {
            if row["distribution"].as_str()? != "PUBLIC" || row["disseminated"] == "NONE" {
                return None;
            }
            let raw = &row["id"];
            let id = match raw.as_u64() {
                Some(value) => value.to_string(),
                None => raw.as_str()?.to_owned(),
            };
            if id.len() != 11 || !id.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            let publication = row["publications"][0]["publicationDate"].as_str();
            let date = publication.and_then(|value| value.split('T').next());
            let detail = joined_detail(row["stiType"].as_str(), date);
            let url = format!("https://ntrs.nasa.gov/citations/{id}");
            record(&id, row["title"].as_str()?, &url, Some(&detail))
        },
        "NASA NTRS 响应缺少报告列表。",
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

    #[test]
    fn specialized_ntrs_only_returns_public_numeric_citation_records() {
        let data = json!({"results":[
            {"id":20240012345_u64,"title":"Public telescope report","distribution":"PUBLIC",
                "stiType":"TECHNICAL_REPORT","publications":[{"publicationDate":"2024-01-20T00:00:00Z"}]},
            {"id":"20240012346","title":"Public second record","distribution":"PUBLIC"},
            {"id":20240012347_u64,"title":"Restricted","distribution":"RESTRICTED"},
            {"id":"../invalid","title":"Unsafe ID","distribution":"PUBLIC"},
            {"id":20240012348_u64,"title":"Unknown distribution"},
            {"id":20240012349_u64,"title":"Removed from dissemination","distribution":"PUBLIC","disseminated":"NONE"}
        ]});
        let rows = ntrs(&data).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].url, "https://ntrs.nasa.gov/citations/20240012345");
        assert_eq!(
            rows[0].detail.as_deref(),
            Some("TECHNICAL_REPORT · 2024-01-20")
        );
        assert_eq!(rows[1].id, "20240012346");
    }
}
