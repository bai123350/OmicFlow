module.exports = async function literatureSummary() {
  const project = {name:"建模调研", path:"C:\\literature-project"};
  const other = {name:"另一项目", path:"C:\\other-project"};
  const original = window.__TAURI__.core.invoke;
  const reads = [];
  let finishRead;
  let summary;
  let archive;
  const archivedReads = [];
  window.__TAURI__.core.invoke = (name, args) => {
    if (name === "read_literature_evidence_archive") {
      archivedReads.push(args);
      return archive instanceof Error ? Promise.reject(archive.message) : Promise.resolve(archive);
    }
    if (name !== "read_literature_summary") return original(name, args);
    reads.push(args);
    if (args.projectPath !== project.path || args.sessionId !== 1) return Promise.resolve(null);
    if (summary) return Promise.resolve(summary);
    return new Promise(resolve => { finishRead = resolve; });
  };
  const find = selector => document.querySelector(selector);
  const reportButton = () => find(".literature-summary-open:not([hidden])");
  const check = (ok, why) => { if (!ok) throw Error(why); };
  const waitFor = async (predicate, why) => {
    for (let attempt = 0; attempt < 80; attempt++) {
      const value = predicate();
      if (value) return value;
      await new Promise(resolve => setTimeout(resolve, 25));
    }
    throw Error(why);
  };
  try {
    await projectDocument();
    const foreign = document.createElement("article");
    window.KagentLiteratureSummary.attach(foreign, {
      mode:"model", action:"research", request_id:"12345678-1234-4123-8123-123456789000",
      source_urls:["https://doi.org/10.1234/graphs"], summary_out_of_scope:true,
    });
    window.KagentLiteratureSummary.refresh(foreign, 1, other.path, () => {});
    check(!reads.length && !foreign.childElementCount, "skip summary requests for receipts from another project");
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1, 1);
    await window.KagentModels.configure({provider:"deepseek", model:"deepseek-chat"});
    const question = find("#chat-question");
    question.value = "调研图分类的文献";
    question.dispatchEvent(new Event("input"));
    find("#chat-send").click();
    const request = await waitFor(() => window.chatRequests.shift(), "research submission missing");
    request.complete({
      user:request.question, mode:"model", action:"research", request_id:request.requestId,
      answer:"科研回答 · PubMed\n\n基准评测需要明确数据划分。[1]\n\n来源\n\n[1] Graph classification · 摘要\n数据划分说明\nDOI：https://doi.org/10.1234/graphs",
      source_urls:["https://doi.org/10.1234/graphs", "https://pubmed.ncbi.nlm.nih.gov/123/"],
      research_tool:{label:"PubMed", status:"succeeded", can_continue:true, continuation_project:project.path,
        synthesis_sources:[{id:1,level:"摘要",text_truncated:false}],
        source_evidence:{project:project.path,sources:[
          {id:1,title:"Graph classification",level:"abstract",text:"固定划分下，两种评测结果相近。"},
        ],claims:[{text:"基准评测需要明确数据划分。[1]",conditions:"",evidence:[
          {source_id:1,relation:"supports",quote:"两种评测结果相近。",condition:"固定划分下"},
        ]}]}},
    });
    await waitFor(() => finishRead, "the finished result should load its standalone summary");
    check(reads[0].requestId === request.requestId && reads[0].sessionId === 1 && reads[0].projectPath === project.path,
      "open the report from the saved receipt and current scope");
    const more = find(".research-continue");
    check(!more || more.disabled || more.hidden, "continuation must wait while the current document is being loaded");
    summary = {title:"文献调研总结", has_archived_evidence:true, report_sha256:"b".repeat(64), path:"C:\\literature-project\\reports\\literature.md",
      evidence_path:"C:\\literature-project\\reports\\literature-evidence.html", file_error:null,
      markdown:"# 文献调研总结\n\n## 主要发现\n\n数据划分会影响评测结果。[1]\n\n## 局限\n\n材料来自摘要。\n\n## 引用\n\n[1] Graph classification <img data-unsafe src=x>"};
    finishRead(summary);
    const open = await waitFor(reportButton, "summary should be ready to open in chat");
    const continueButton = await waitFor(() => find(".research-continue:enabled"), "offer continuation after the summary");
    const sourceButton = find(".preferred-source");
    const actions = continueButton.parentElement;
    const bounds = button => button.getBoundingClientRect();
    check(sourceButton.parentElement === actions && sourceButton.previousElementSibling === continueButton &&
      bounds(continueButton).top === bounds(sourceButton).top && bounds(continueButton).right < bounds(sourceButton).left,
      "continue and open source share one action row in keyboard order");
    actions.style.width = Math.ceil(Math.max(bounds(continueButton).width, bounds(sourceButton).width)) + "px";
    check(bounds(sourceButton).top >= bounds(continueButton).bottom && actions.scrollWidth <= actions.clientWidth,
      "research actions wrap without overflowing a narrow receipt");
    actions.style.removeProperty("width");
    check(open.compareDocumentPosition(continueButton) & Node.DOCUMENT_POSITION_FOLLOWING,
      "the document appears before the optional continuation control");
    open.click();
    const dialog = find("#literature-summary-dialog");
    check(dialog.open && dialog.textContent.includes("数据划分会影响评测结果") && dialog.textContent.includes("材料来自摘要") &&
      dialog.textContent.includes(summary.path) && dialog.textContent.includes(summary.evidence_path) && !dialog.querySelector("[data-unsafe]"),
      "the document displays substantive summary, limitations and its saved location safely");
    const sourceReview = dialog.querySelector(".claim-review details");
    check(sourceReview?.querySelector("summary").textContent.includes("基准评测需要明确数据划分"),
      "the saved summary opens the claim review for the same research receipt");
    sourceReview.querySelector("summary").click();
    check(sourceReview.open && sourceReview.querySelector("blockquote").textContent === "两种评测结果相近。" &&
      sourceReview.querySelector(".claim-source .claim-conditions").textContent.includes("固定划分下"),
      "original supporting text and its conditions can be inspected inside the summary document");
    const archiveButton = () => [...dialog.querySelectorAll("button")].find(button => button.textContent === "查看归档证据");
    check(!archivedReads.length, "opening a summary does not load the archived evidence");
    check(archiveButton(), "the summary should open its archived evidence");
    archive = {sha256:"a".repeat(64), html:`<main><h1>离线证据包</h1>
      <section><h2>主题检索 · Crossref</h2><pre>已读 1 页 · 返回 1 条 · 去重新增 1 条</pre></section>
      <section><h2>主题检索 · OpenAlex</h2><pre>已读 1 页 · 返回 1 条 · 去重新增 0 条</pre></section>
      <section><h2>引文追踪 · OpenAlex</h2><pre>待执行</pre></section>
      <section><h2>来源 [1] Graph classification</h2><pre>检索来源：crossref、openalex\n第 7 页\n固定划分下，两个队列具有相似的表现。&lt;img data-unsafe&gt;</pre></section>
      <section><h2>结论 · 复核</h2><pre>支持证据 [1] 两个队列具有相似的表现。</pre></section></main>`};
    archiveButton().click();
    const back = await waitFor(() => [...dialog.querySelectorAll("button")].find(button => button.textContent === "返回总结"), "missing return from archive");
    const source = await waitFor(() => [...dialog.querySelectorAll("details > summary")].find(node => node.textContent === "来源 [1] Graph classification"), "missing archived source");
    source.click();
    const database = [...dialog.querySelectorAll("details > summary")].find(node => node.textContent === "主题检索 · OpenAlex");
    database.click();
    check(database.parentElement.open && database.parentElement.textContent.includes("已读 1 页 · 返回 1 条 · 去重新增 0 条") &&
      source.parentElement.textContent.includes("检索来源：crossref、openalex") && dialog.textContent.includes("引文追踪 · OpenAlex"),
      "database retrieval, citation tracing and the shared source's two providers are visible in the frozen record");
    check(source.parentElement.open && source.parentElement.textContent.includes("第 7 页") &&
      source.parentElement.textContent.includes("两个队列具有相似的表现。<img data-unsafe>") && !dialog.querySelector("[data-unsafe]"),
      "inspect the text and page captured in the immutable source, independent of the live review");
    check(dialog.textContent.includes(archive.sha256) && dialog.textContent.includes("支持证据 [1]") &&
      archivedReads[0].requestId === request.requestId && archivedReads[0].reportSha256 === summary.report_sha256 &&
      archivedReads[0].sessionId === 1 && archivedReads[0].projectPath === project.path,
      "bind every archive read and fingerprint to this saved report");
    back.click();
    check(dialog.contains(sourceReview) && sourceReview.open, "return to the same open claim review");
    for (const [failed, message] of [[null,"未找到这份总结的归档证据"],[new Error("证据包与冻结的报告链接不匹配。"),"证据包与冻结的报告链接不匹配"]]) {
      archive = failed;
      archiveButton().click();
      await waitFor(() => dialog.textContent.includes(message), "missing archive read status: " + message);
      [...dialog.querySelectorAll("button")].find(button => button.textContent === "返回总结").click();
    }
    find("#literature-summary-close").click();
    check(!window.chatRequests.length, "reading or closing the document cannot start another research round");
    window.KagentNavigation.openWorkspace(other);
    await waitFor(() => !reportButton(), "a different project cannot open the saved report");
    summary = {...summary, evidence_path:null, has_archived_evidence:false};
    window.KagentNavigation.openWorkspace(project);
    (await waitFor(reportButton, "the document can be reopened from its saved receipt")).click();
    check(!archiveButton() && dialog.textContent.includes("数据划分会影响评测结果"), "legacy summaries reopen without inventing an archive");
    find("#literature-summary-close").click();
    await waitFor(() => find(".research-continue:enabled"), "the original continuation is available in the original project");
    find(".research-continue").click();
    const next = await waitFor(() => window.chatRequests.shift(), "explicit continuation starts exactly one round");
    check(next.continueFrom === request.requestId && next.sessionId === 1,
      "the user chooses to continue from the matching saved receipt");
    next.reject("fixture complete");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
};
