module.exports = async function checkLiveDatabaseSearches() {
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const get = id => document.getElementById(id);
  const log = get("chat-log");
  const searches = () => log.querySelector(".agent-run-progress .database-searches");
  const pubmed = {database:"pubmed", label:"PubMed", kind:"topic", status:"planned", pages_read:0, returned:0, added:0};
  const crossref = {...pubmed, database:"crossref", label:"Crossref"};
  const openalex = {...pubmed, database:"openalex", label:"OpenAlex", kind:"citations"};
  const page = {...pubmed, status:"succeeded", pages_read:1, returned:5, added:4,
    omitted_batches:2, batches:[
      {page:1, status:"failed", query:"fee <img>", reason:"HTTP 503"},
      {page:1, status:"succeeded", query:"fee <img>", returned:5},
      {page:1, status:"cached", query:"fee <img>", added:1},
    ]};
  async function send(question) {
    const input = get("chat-question");
    input.value = question;
    input.dispatchEvent(new Event("input"));
    get("chat-send").click();
    await tick();
    const request = window.chatRequests.shift();
    check(request?.question === question, "the composer sent its research request");
    return request;
  }
  function emit(id, revision, rows, current = null) {
    window.emitDatabaseSearches({request_id:id, revision, database_searches:rows,
      active_search:current && {database:current.database, kind:current.kind}});
  }
  const status = (group, label) => [...group.querySelectorAll("li")]
    .find(row => row.querySelector("strong")?.textContent === label)?.querySelector(".database-search-status")?.textContent;
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace();
    await window.KagentChat.selectSession(1, 1);
    const first = await send("请用 PubMed 和 Crossref 检索开放获取期刊的论文处理费，并用 OpenAlex 追踪引文。");
    const id = first.requestId;
    const trace = log.querySelector(".agent-run-progress");
    const step = {id:1, label:"OpenAlex MCP · 追踪引文", source:"research", state:"running", output:"取引文"};
    window.emitAgentTrace({request_id:id, elapsed_ms:10, steps:[step]});
    emit("other-request", 99, [openalex], openalex);
    check(!searches(), "another request and a citation trace label cannot create database coverage");
    emit(id, 1, [pubmed, crossref], pubmed);
    check(searches()?.nextElementSibling === trace.querySelector(".agent-trace-steps"), "live coverage appears above the execution steps");
    check(status(searches(), "PubMed") === "正在检索" && status(searches(), "Crossref") === "待执行" &&
      searches().textContent.includes("主题检索 · 0/2 库已返回"), "starting a query does not count as returning a page");
    const summary = trace.querySelector("summary");
    summary.focus();
    summary.click();
    emit(id, 2, [page, crossref, openalex], openalex);
    check(!trace.open && document.activeElement === summary, "a new database snapshot preserves the keyboard focus and the user's disclosure");
    summary.click();
    const [topic, citations] = searches().querySelectorAll(".database-search-group");
    const batches = topic.querySelector("details");
    check(batches?.textContent.includes("fee <img>") && !batches.querySelector("img") &&
      batches.textContent.includes("HTTP 503") && batches.textContent.includes("已省略 2 条") &&
      batches.textContent.includes("缓存补入 1 条"), "show the query as text, earlier errors, omissions and cached additions");
    batches.open = true;
    check(topic.textContent.includes("主题检索 · 1/2 库已返回") && topic.textContent.includes("返回 5 条") &&
      status(topic, "PubMed") === "已返回" && status(topic, "Crossref") === "待执行" &&
      citations.textContent.includes("引文追踪 · 0/1 库已返回") && status(citations, "OpenAlex") === "正在检索",
      "primary results, the pending second topic query and active citation traversal stay distinct");
    for (const revision of [1, 2]) emit(id, revision, [pubmed], pubmed);
    check(searches().contains(citations), "late and duplicate revisions do not replace newer coverage");
    window.KagentLocale.setLanguage("en");
    check(citations.innerText.includes("Searching") && topic.innerText.includes("Returned") &&
      searches().scrollWidth <= searches().clientWidth + 1, "live states translate and fit a narrow receipt");
    window.KagentLocale.setLanguage("zh-CN");
    const failed = {...crossref, status:"failed", reason:"HTTP 429"};
    const skipped = {...openalex, status:"skipped", reason:"本轮页数已用完"};
    const steps = Array.from({length:22}, (_, n) => ({id:n+1, source:"model", label:"评估文献范围", state:"succeeded"}));
    window.emitAgentTrace({request_id:id, elapsed_ms:500, steps});
    log.scrollTop = 0;
    check(log.scrollHeight > log.clientHeight + 50, "the long trace can be scrolled independently");
    emit(id, 3, [page, failed, skipped]);
    check(searches().querySelector("details")?.open, "database updates preserve expanded query history");
    check(status(searches(), "Crossref") === "失败" && status(searches(), "OpenAlex") === "已跳过" &&
      searches().textContent.includes("HTTP 429") && log.scrollTop === 0,
      "failure and skip reasons are shown without moving a reader who scrolled up");
    log.scrollTop = log.scrollHeight;
    emit(id, 4, [page, {...failed, reason:"检索服务暂时无法响应。".repeat(25)}, skipped]);
    check(log.scrollTop + log.clientHeight >= log.scrollHeight - 3, "a reader at the end follows a growing coverage panel");
    const final = {...crossref, status:"succeeded", pages_read:1, returned:0, added:0};
    const saved = {user:first.question, request_id:id, answer:"整理完成", mode:"model", action:"research",
      research_tool:{label:"PubMed", status:"succeeded", database_searches:[page, final]}};
    first.complete(saved);
    await tick();
    emit(id, 5, [failed]);
    const receipt = log.querySelector(".agent-run-receipt");
    check(receipt.querySelectorAll(".database-searches").length === 1 && receipt.textContent.includes("主题检索 · 2/2 库已返回") &&
      !receipt.querySelector(".database-searches").textContent.includes("OpenAlex"), "the final receipt replaces live rows, including a zero-match page");
    const second = await send("请用 PubMed 和 Crossref 调研学术期刊的出版费用。");
    emit(id, 7, [failed]);
    check(!searches(), "a fresh request does not inherit completed database events");
    emit(second.requestId, 1, [page, crossref], crossref);
    second.reject("连接中断");
    await tick();
    const interrupted = [...log.querySelectorAll(".agent-run-receipt")].at(-1);
    check(interrupted.textContent.includes("执行中断") && interrupted.textContent.includes("返回 5 条") &&
      status(interrupted, "Crossref") === "状态待确认" && !interrupted.textContent.includes("正在检索"),
      "a broken transport retains confirmed counts and leaves the in-flight database unconfirmed");
    window.turns.push({...saved, mode:"replay", request_id:crypto.randomUUID(), execution_trace:{elapsed_ms:10, steps:[step]}});
    await window.KagentChat.selectSession(1, 1);
    check(log.querySelectorAll(".database-searches").length === 1 &&
      log.querySelector(".database-searches details")?.textContent.includes("HTTP 503") &&
      log.querySelector(".database-searches").textContent.includes("主题检索 · 2/2 库已返回"),
      "reopening restores only the authoritative receipt and does not portray replayed data as a fresh search");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
};
