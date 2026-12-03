use super::{
    citations, find, lookup, supports_paging, supports_publication_years,
    validate_publication_years, CitationDirection, CitationNeighbors, PublicationYears, SearchPage,
    Source, LIMIT,
};
use crate::research::mcp_stdio::{Session, MAX_FRAME, VERSION};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    io::{self, BufRead, Read, Write},
    process::Stdio,
    time::Duration,
};
use tokio::io::BufReader;

const TOOL: &str = "search";
const CITATIONS: &str = "expand_citations";
const CLIENT_TIMEOUT: Duration = Duration::from_secs(30);

fn name(source: &Source) -> String {
    format!("omicflow-{}", source.id)
}

pub(crate) fn serve(id: &str) -> io::Result<()> {
    let source = find(id).ok_or(io::Error::new(
        io::ErrorKind::InvalidInput,
        "unknown MCP profile",
    ))?;
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut server = Server {
        source,
        initialized: false,
        ready: false,
    };
    loop {
        let mut frame = Vec::new();
        if (&mut input)
            .take(MAX_FRAME + 1)
            .read_until(b'\n', &mut frame)?
            == 0
        {
            return Ok(());
        }
        if frame.len() as u64 > MAX_FRAME || frame.last() != Some(&b'\n') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid MCP frame",
            ));
        }
        let response = match serde_json::from_slice(&frame) {
            Ok(request) => tauri::async_runtime::block_on(server.handle(request)),
            Err(_) => Some(error(Value::Null, -32700, "Parse error")),
        };
        if let Some(response) = response {
            serde_json::to_writer(&mut output, &response)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    name: String,
    arguments: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    query: String,
    #[serde(default)]
    page_index: u32,
    papers_only: Option<bool>,
    #[serde(default)]
    publication_years: PublicationYears,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CitationQuery {
    seed_url: String,
    direction: CitationDirection,
    #[serde(default)]
    publication_years: PublicationYears,
}

struct Server {
    source: &'static Source,
    initialized: bool,
    ready: bool,
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn publication_years_schema() -> Value {
    json!({"type":"object","properties":{
        "from":{"type":"integer","minimum":1000,"maximum":9999,"description":"起始发表年份（含）"},
        "to":{"type":"integer","minimum":1000,"maximum":9999,"description":"截止发表年份（含）"},
        "from_date":{"type":"string","format":"date","description":"起始发表日期（含，YYYY-MM-DD）"},
        "to_date":{"type":"string","format":"date","description":"截止发表日期（含，YYYY-MM-DD）"}
    },"additionalProperties":false})
}

impl Server {
    async fn handle(&mut self, request: Value) -> Option<Value> {
        let id = request.get("id");
        let method = request["method"].as_str();
        if request["jsonrpc"] != "2.0"
            || method.is_none()
            || id.is_some_and(|id| !(id.is_string() || id.is_i64() || id.is_u64()))
        {
            return Some(error(Value::Null, -32600, "Invalid request"));
        }
        let method = method.unwrap();
        let Some(id) = id.cloned() else {
            if method == "notifications/initialized" && self.initialized {
                self.ready = true;
            }
            return None;
        };
        let result = match method {
            "initialize" if !self.initialized => {
                if !request["params"]["protocolVersion"].is_string() {
                    return Some(error(id, -32602, "Invalid initialization parameters"));
                }
                self.initialized = true;
                json!({"protocolVersion":VERSION,"capabilities":{"tools":{}},
                    "serverInfo":{"name":name(self.source),"title":self.source.title,
                        "version":env!("CARGO_PKG_VERSION")}})
            }
            "ping" => json!({}),
            _ if !self.ready => return Some(error(id, -32002, "Server not initialized")),
            "tools/list" => {
                let mut properties =
                    json!({"query":{"type":"string","minLength":1,"maxLength":256}});
                if supports_paging(self.source) {
                    properties["page_index"] = json!({"type":"integer","minimum":0,"maximum":u32::MAX,
                        "description":"从 0 开始的页码。has_more 为 true 时可递增页码继续检索。"});
                }
                if self.source.id == "crossref" {
                    properties["papers_only"] = json!({"type":"boolean","default":false,
                        "description":"仅检索期刊文章、会议论文、预印本与工作论文。"});
                }
                if supports_publication_years(self.source) {
                    properties["publication_years"] = publication_years_schema();
                }
                let mut tools = vec![json!({
                    "name":TOOL,"title":self.source.title,"description":self.source.description,
                    "inputSchema":{"type":"object","properties":properties,
                        "required":["query"],"additionalProperties":false},
                    "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":true}
                })];
                if self.source.id == "openalex" {
                    tools.push(json!({
                        "name":CITATIONS, "title":"OpenAlex 引文追踪",
                        "description":"查询已取得论文的参考文献、引用本文的研究或两个方向。每个方向最多返回五条题录。",
                        "inputSchema":{"type":"object","properties":{
                            "seed_url":{"type":"string","maxLength":2048,"description":"已取得论文的 PubMed、DOI 或 OpenAlex 规范链接"},
                            "direction":{"type":"string","enum":["references","cited_by","both"]},
                            "publication_years":publication_years_schema()},
                            "required":["seed_url","direction"],"additionalProperties":false},
                        "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":true}
                    }));
                }
                json!({"tools": tools})
            }
            "tools/call" => {
                let Ok(call) = serde_json::from_value::<Call>(request["params"].clone()) else {
                    return Some(error(id, -32602, "Invalid tool parameters"));
                };
                let outcome = match call.name.as_str() {
                    TOOL => {
                        let Ok(query) = serde_json::from_value::<Query>(call.arguments) else {
                            return Some(error(id, -32602, "Invalid search parameters"));
                        };
                        if query.papers_only.is_some() && self.source.id != "crossref" {
                            return Some(error(id, -32602, "Unknown search parameter"));
                        }
                        lookup(
                            self.source,
                            query.query.trim(),
                            query.page_index,
                            query.papers_only.unwrap_or(false),
                            query.publication_years,
                        )
                        .await
                        .map(|page| json!(page))
                    }
                    CITATIONS if self.source.id == "openalex" => {
                        let Ok(query) = serde_json::from_value::<CitationQuery>(call.arguments)
                        else {
                            return Some(error(id, -32602, "Invalid citation parameters"));
                        };
                        citations::expand(&query.seed_url, query.direction, query.publication_years)
                            .await
                            .map(|graph| json!(graph))
                    }
                    _ => return Some(error(id, -32602, "Unknown tool")),
                };
                match outcome {
                    Ok(result) => {
                        json!({"structuredContent":result,"content":[{"type":"text","text":result.to_string()}],"isError":false})
                    }
                    Err(message) => {
                        json!({"content":[{"type":"text","text":message}],"isError":true})
                    }
                }
            }
            _ => return Some(error(id, -32601, "Method not found")),
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}

pub(crate) async fn search_mounted_page_in_years(
    source: &Source,
    query: &str,
    page_index: u32,
    years: PublicationYears,
) -> Result<SearchPage, String> {
    validate_publication_years(source, years)?;
    // Check with the desktop's credentials before crossing the process boundary.
    super::validate_public_query(query.trim())?;
    // These public servers require pacing across desktop conversations, even
    // though each selected MCP call runs in its own child process.
    type Slot = tokio::sync::Mutex<Option<tokio::time::Instant>>;
    static ARXIV: Slot = Slot::const_new(None);
    static OPEN_LIBRARY: Slot = Slot::const_new(None);
    static LOC: Slot = Slot::const_new(None);
    let (slot, seconds) = match source.id {
        "arxiv" => (&ARXIV, 3),
        "open-library" => (&OPEN_LIBRARY, 1),
        "loc-archives" => (&LOC, 3),
        _ => return search_process(source, query, page_index, years).await,
    };
    let mut last = slot.lock().await;
    if let Some(previous) = *last {
        tokio::time::sleep_until(previous + Duration::from_secs(seconds)).await;
    }
    let result = search_process(source, query, page_index, years).await;
    *last = Some(tokio::time::Instant::now());
    result
}

async fn search_process(
    source: &Source,
    query: &str,
    page_index: u32,
    years: PublicationYears,
) -> Result<SearchPage, String> {
    let mut arguments = json!({"query": query});
    if source.id == "crossref" {
        arguments["papers_only"] = json!(true);
    }
    if page_index > 0 {
        arguments["page_index"] = json!(page_index);
    }
    if years.is_restricted() {
        arguments["publication_years"] = json!(years);
    }
    let result = call_process(source, TOOL, arguments, CLIENT_TIMEOUT).await?;
    let page = serde_json::from_value::<SearchPage>(result)
        .map_err(|_| "科研 MCP 返回无效的书目记录。")?;
    if page.records.len().saturating_add(page.excluded_retracted) > LIMIT
        || (source.id != "openalex" && page.excluded_retracted != 0)
        || page.records.iter().any(|row| {
            super::citation_url(&row.url).is_none()
                || (!row.identity_urls.is_empty()
                    && (source.id != "openalex"
                        || row.identity_urls.len() > 2
                        || row
                            .identity_urls
                            .iter()
                            .any(|url| !citations::is_paper_alias(url))))
        })
    {
        return Err("科研 MCP 返回超量或无法核验的来源。".into());
    }
    Ok(page)
}

pub(crate) async fn expand_mounted_citations_in_years(
    seed_url: &str,
    direction: CitationDirection,
    years: PublicationYears,
) -> Result<CitationNeighbors, String> {
    let years = years.validate()?;
    if !citations::citation_seed_supported(seed_url) {
        return Err("引文检索需要已取得论文的 PubMed、DOI 或 OpenAlex 规范链接。".into());
    }
    let source = find("openalex").ok_or("OpenAlex MCP 未挂载。")?;
    let mut arguments = json!({"seed_url":seed_url, "direction":direction});
    if years.is_restricted() {
        arguments["publication_years"] = json!(years);
    }
    let value = call_process(source, CITATIONS, arguments, Duration::from_secs(45)).await?;
    let graph = serde_json::from_value::<CitationNeighbors>(value)
        .map_err(|_| "OpenAlex MCP 返回无效的引文记录。")?;
    if graph.seed_url != seed_url
        || graph.references.is_some() != (direction != CitationDirection::CitedBy)
        || graph.cited_by.is_some() != (direction != CitationDirection::References)
        || [&graph.references, &graph.cited_by]
            .into_iter()
            .flatten()
            .any(|batch| {
                batch
                    .records
                    .len()
                    .saturating_add(batch.pending_checks.len())
                    .saturating_add(batch.excluded_retracted)
                    > LIMIT
                    || batch
                        .pending_checks
                        .iter()
                        .any(|check| !citations::citation_seed_supported(&check.url))
                    || batch.records.iter().any(|r| {
                        super::citation_url(&r.record.url).is_none()
                            || r.record.identity_urls.len() > 2
                            || r.record
                                .identity_urls
                                .iter()
                                .any(|url| !citations::is_paper_alias(url))
                    })
            })
    {
        return Err("OpenAlex MCP 引文与指定来源或方向不符。".into());
    }
    Ok(graph)
}

async fn call_process(
    source: &Source,
    tool: &str,
    arguments: Value,
    timeout: Duration,
) -> Result<Value, String> {
    #[cfg(test)]
    if tool == TOOL {
        if let Ok(page) = super::SEARCH_PAGE_FIXTURE.try_with(|reply| reply(source.id, &arguments))
        {
            return Ok(page);
        }
    }
    #[cfg(test)]
    if tool == CITATIONS
        && citations::CITATION_FIXTURE_ENDPOINT
            .try_with(|_| ())
            .is_ok()
    {
        let mut server = Server {
            source: find(source.id).unwrap(),
            initialized: true,
            ready: true,
        };
        let reply = server
            .handle(json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":tool,"arguments":arguments}}))
            .await
            .unwrap();
        let result = &reply["result"];
        if result["isError"] == true {
            return Err(result["content"][0]["text"].as_str().unwrap().to_owned());
        }
        return Ok(result["structuredContent"].clone());
    }
    let executable = std::env::current_exe().map_err(|_| "无法定位内置科研 MCP 程序。")?;
    let mut command = crate::model_credentials::command_without_model_keys(executable);
    crate::network::configure_mcp_process(&mut command, true)?;
    if source.id == "openalex" {
        crate::model_credentials::services::configure_openalex_mcp(&mut command)?;
    }
    command
        .args(["--mcp-source", source.id])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    let mut child = command.spawn().map_err(|_| "无法启动内置科研 MCP 服务。")?;
    let stdin = child.stdin.take().ok_or("科研 MCP 缺少输入流。")?;
    let stdout = child.stdout.take().ok_or("科研 MCP 缺少输出流。")?;
    let result = tokio::time::timeout(timeout, async {
        let mut session = Session::new(BufReader::new(stdout), stdin, source.title);
        session.initialize(&name(source)).await?;
        let catalog = session.request("tools/list", json!({})).await?;
        let read_only = catalog["tools"].as_array().is_some_and(|tools| {
            tools
                .iter()
                .any(|entry| entry["name"] == tool && entry["annotations"]["readOnlyHint"] == true)
        });
        if !read_only {
            return Err("科研 MCP 缺少注册的只读检索能力。".into());
        }
        session.call(tool, arguments, true).await
    })
    .await;
    let _ = tokio::time::timeout(Duration::from_secs(2), child.kill()).await;
    result.map_err(|_| "科研 MCP 检索超时，请缩短关键词或稍后重试。")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn desktop_validates_public_query_before_handing_it_to_a_source_process() {
        super::super::SEARCH_PAGE_FIXTURE
            .scope(
                |_, _| panic!("a private query reached the connector"),
                async {
                    assert!(search_mounted_page_in_years(
                        find("crossref").unwrap(),
                        r"C:\private\experiment",
                        0,
                        PublicationYears::default(),
                    )
                    .await
                    .is_err());
                },
            )
            .await;
    }

    #[tokio::test]
    async fn mounted_search_sends_typed_years_without_changing_query_or_page() {
        let from_only = PublicationYears {
            from: Some(2021),
            to: None,
            ..PublicationYears::default()
        };
        let bounded = PublicationYears {
            from: Some(2021),
            to: Some(2024),
            ..PublicationYears::default()
        };
        let precise = PublicationYears {
            from_date: chrono::NaiveDate::from_ymd_opt(2023, 12, 2),
            to_date: chrono::NaiveDate::from_ymd_opt(2026, 12, 2),
            ..PublicationYears::default()
        };
        super::super::SEARCH_PAGE_FIXTURE
            .scope(
                |source, args| {
                    assert_eq!(args["query"], "melanoma");
                    match source {
                        "crossref" => {
                            assert_eq!(args["papers_only"], true);
                            assert_eq!(args["page_index"], 2);
                            assert_eq!(args["publication_years"], json!({"from":2021,"to":2024}));
                        }
                        "openalex" => {
                            assert!(args.get("papers_only").is_none());
                            if args.get("page_index").is_none() {
                                assert_eq!(args["publication_years"], json!({"from":2021}));
                            } else {
                                assert_eq!(args["page_index"], 1);
                                assert_eq!(
                                    args["publication_years"],
                                    json!({"from_date":"2023-12-02","to_date":"2026-12-02"})
                                );
                            }
                        }
                        _ => panic!("Unsupported source started a scoped lookup"),
                    }
                    json!({"records":[],"total":0,"has_more":false})
                },
                async {
                    search_mounted_page_in_years(find("crossref").unwrap(), "melanoma", 2, bounded)
                        .await
                        .unwrap();
                    search_mounted_page_in_years(
                        find("openalex").unwrap(),
                        "melanoma",
                        0,
                        from_only,
                    )
                    .await
                    .unwrap();
                    search_mounted_page_in_years(find("openalex").unwrap(), "melanoma", 1, precise)
                        .await
                        .unwrap();
                    let message = search_mounted_page_in_years(
                        find("arxiv").unwrap(),
                        "melanoma",
                        0,
                        bounded,
                    )
                    .await
                    .unwrap_err();
                    assert!(message.contains("未提供按发表年份筛选"));
                },
            )
            .await;
    }

    #[tokio::test]
    async fn stdio_rejects_invalid_or_unsupported_publication_years_before_lookup() {
        for (source, years, text) in [
            ("crossref", json!({"from":2025,"to":2024}), "起始年"),
            ("openalex", json!({"from":21}), "四位年份"),
            ("arxiv", json!({"to":2024}), "未提供按发表年份筛选"),
        ] {
            let mut server = Server {
                source: find(source).unwrap(),
                initialized: true,
                ready: true,
            };
            let reply = server.handle(json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                "params":{"name":TOOL,"arguments":{"query":"melanoma","publication_years":years}}
            })).await.unwrap();
            assert_eq!(reply["result"]["isError"], true);
            assert!(reply["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains(text));
        }
    }

    #[tokio::test]
    async fn every_registered_profile_exposes_one_read_only_search_and_rejects_private_input() {
        for source in super::super::all() {
            let mut server = Server {
                source,
                initialized: false,
                ready: false,
            };
            let init = server
                .handle(json!({"jsonrpc":"2.0","id":"start","method":"initialize",
                "params":{"protocolVersion":VERSION}}))
                .await
                .unwrap();
            assert_eq!(init["result"]["serverInfo"]["name"], name(source));
            assert_eq!(init["id"], "start");
            let early = server
                .handle(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}))
                .await
                .unwrap();
            assert_eq!(early["error"]["code"], -32002);
            assert!(server
                .handle(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
                .await
                .is_none());
            let catalog = server
                .handle(json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}))
                .await
                .unwrap();
            let tools = catalog["result"]["tools"].as_array().unwrap();
            assert_eq!(tools.len(), if source.id == "openalex" { 2 } else { 1 });
            if source.id == "openalex" {
                assert_eq!(tools[1]["name"], CITATIONS);
                assert_eq!(tools[1]["annotations"]["readOnlyHint"], true);
                assert_eq!(
                    tools[1]["inputSchema"]["required"],
                    json!(["seed_url", "direction"])
                );
                assert!(tools[1]["inputSchema"]["properties"]["publication_years"].is_object());
            }
            assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
            let schema = &tools[0]["inputSchema"];
            assert_eq!(schema["required"], json!(["query"]));
            assert_eq!(
                schema["properties"]["papers_only"].is_object(),
                source.id == "crossref"
            );
            assert_eq!(
                schema["properties"]["page_index"].is_object(),
                supports_paging(source)
            );
            assert_eq!(
                schema["properties"]["publication_years"].is_object(),
                matches!(source.id, "crossref" | "openalex")
            );
            if supports_publication_years(source) {
                let scope = &schema["properties"]["publication_years"]["properties"];
                assert_eq!(scope["from_date"]["format"], "date");
                assert_eq!(scope["to_date"]["format"], "date");
            }
            let blocked = server
                .handle(json!({"jsonrpc":"2.0","id":4,"method":"tools/call",
                "params":{"name":"search","arguments":{"query":"C:\\private"}}}))
                .await
                .unwrap();
            assert_eq!(blocked["result"]["isError"], true);
            let unknown = server
                .handle(json!({"jsonrpc":"2.0","id":5,"method":"tools/call",
                "params":{"name":"delete","arguments":{"query":"text"}}}))
                .await
                .unwrap();
            assert_eq!(unknown["error"]["code"], -32602);
        }
    }
}
