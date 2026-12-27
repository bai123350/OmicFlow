module.exports = async function checkWorkspaceCitationEvidence() {
  const get = id => document.getElementById(id);
  const check = (condition, message) => { if (!condition) throw Error(message); };
  const waitFor = async (condition, message) => {
    for (let attempt = 0; attempt < 120; attempt++) {
      const result = condition();
      if (result) return result;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(message);
  };

  const project = {name:"文献原文来源",path:"C:\\Research\\SourceText"};
  const otherProject = {name:"另一项目",path:"C:\\Research\\OtherSources"};
  const requestId = "9df8df7c-3d83-4af3-9365-9200fe6621f0";
  const legacyId = "385a8dc3-956a-4def-bdd6-84cb625a3a43";
  const wrongId = "27b8cc66-69e9-4dfa-b7eb-ea2ffa84fdb0";
  const requestTitle = "核对资料的句子来源";
  const oldTitle = "只有传统参考文献的答复";
  const wrongTitle = "携带其他项目证据的答复";
  const titles = ["主目录记录", "核验记录的正文", "方法说明的摘要"];
  const text = "记录仅覆盖明确列出的条目。\n<strong>标签是引文的一部分</strong>。";
  const abstract = "摘要说明此次记录的对象范围。";
  const metadata = "题录附注看似引文但没有保存原文。";
  const unauthorized = "其他项目的原文不应在此显示。";
  const deniedDetail = "native-failure-internal-fixture";
  const providers = [{id:2,providers:["wisp-study"]}];
  const calls = [];
  const copies = [];
  const historyReads = [];
  let rejectWisp = false;
  const invoke = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = async (command, args) => {
    if (command === "chat_history") historyReads.push(args?.projectPath);
    if (command === "workspace_research_overview") return {tasks:[],artifacts:[],truncated:false};
    if (command === "open_wisp_study_source") {
      calls.push(args);
      if (rejectWisp) throw Error(deniedDetail);
      return null;
    }
    return invoke(command, args);
  };
  Object.defineProperty(navigator, "clipboard", {configurable:true, value:{
    async writeText(value) { copies.push(value); },
  }});

  function turn(request_id, user, type) {
    const source_urls = titles.map((_,index) => `https://doi.org/10.1234/${type}-${index + 1}`);
    return {user,request_id,mode:"model",action:"research",source_urls,evidence:[],
      answer:["科研回答 · 资料核验", "仅限已列出的条目，研究对象的范围可能不同 [2][3]。仅有题录的观察待核实 [1]。", "来源",
        ...titles.flatMap((title,index) => [`[${index + 1}] ${title}`, `DOI：${source_urls[index]}`, ...(index === 0 ? [metadata] : [])])].join("\n"),
      research_tool:{label:"WispStudy",status:"succeeded",source_providers:providers,continuation_project:project.path,
        synthesis_sources:[{id:1,level:"题录",text_truncated:false},{id:2,level:"全文节选",text_truncated:true},
          {id:3,level:"摘要",text_truncated:false}]}};
  }

  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    const modern = turn(requestId, requestTitle, "modern");
    modern.desk_literature = {project:project.path, sources:[]};
    modern.claim_assessment = {uncovered:false, unreviewed_ids:[], claims:[
      {missing_source_ids:[], supporting_source_ids:[2], contrary_source_ids:[3], truncated_source_ids:[2], matched_entries:[0,1]},
      {missing_source_ids:[1], supporting_source_ids:[], contrary_source_ids:[], truncated_source_ids:[], matched_entries:[]}
    ]};
    modern.research_tool.source_evidence = {project:project.path,sources:[
      {id:1,title:titles[0],level:"bibliography"},
      {id:2,title:titles[1],level:"fulltext_excerpt",text,truncated:true,page:7,wisp_study:{library_id:"L-approved-library",paper_id:"approved-paper",page:7}},
      {id:3,title:titles[2],level:"abstract",text:abstract},
    ],claims:[
      {text:"仅限已列出的条目，研究对象的范围可能不同 [2][3]。",conditions:"仅限已列出的条目",evidence:[
        {source_id:2,relation:"supports",quote:"<strong>标签是引文的一部分</strong>",condition:"明确列出的条目"},
        {source_id:3,relation:"contradicts",quote:abstract,condition:"此次记录的对象范围"},
      ]},
      {text:"仅有题录的观察待核实 [1]。",evidence:[],missing_source_ids:[1]},
    ]};
    const obsolete = turn(wrongId, wrongTitle, "obsolete");
    obsolete.research_tool.source_evidence = {project:otherProject.path,sources:[{
      id:2,title:titles[1],level:"fulltext_excerpt",text:unauthorized,page:19,wisp_study:{library_id:"L-unrelated-library",paper_id:"other-paper",page:19},
    }],claims:[{text:"题外的结论",evidence:[{source_id:2,relation:"supports",quote:unauthorized}]}]};
    window.turns.push(modern, turn(legacyId, oldTitle, "legacy"), obsolete);
    await waitFor(() => historyReads.includes(project.path) && !get("chat-model-toggle").disabled,
      "the first history read finishes in the open project");
    await window.KagentChat.selectSession(1, 1);
    check(historyReads.includes(project.path), "history requests the citation records for the open project");
    const selected = () => get("research-evidence").querySelector(".research-citation[data-selected]");
    const reply = title => [...get("chat-log").querySelectorAll(".chat-turn")]
      .find(row => row.querySelector(".chat-user")?.textContent === title);
    const review = reply(requestTitle).querySelector(".claim-review");
    const caution = reply(requestTitle).querySelector(".claim-notice[data-limited]");
    check(caution && caution.textContent.includes("待核实") && caution.textContent.includes("有相反证据") &&
      caution.textContent.includes("缺少结果证据") && caution.textContent.includes("原文已截断") &&
      caution.nextElementSibling.classList.contains("answer-prose"),
      "projected limitations appear before a synthesis without requiring expansion");
    check(review && !reply(oldTitle).querySelector(".claim-review") && !reply(wrongTitle).querySelector(".claim-review"),
      "only the current project's structured synthesis receipt creates a claim review");
    const details = review.querySelectorAll("details");
    check(details.length === 2 && !details[0].open && details[0].querySelector("summary").textContent.includes("研究对象的范围"),
      "each reported conclusion is a separately expandable claim");
    reply(requestTitle).querySelector(".answer-prose .claim-jump").click();
    check(details[0].open && details[0].querySelector("summary") === document.activeElement,
      "clicking a conclusion in ordinary answer prose focuses its evidence review");
    const cards = details[0].querySelectorAll(".claim-source");
    const compound = structuredClone(modern);
    const claims = compound.research_tool.source_evidence.claims;
    claims[0].text = "甲地用电量下降，乙地成本也下降 [2][3]。";
    const status = compound.claim_assessment.claims[0];
    status.atoms = [
      {text:"甲地用电量下降",matched_entries:[0,1]},
      {text:"乙地成本也下降",matched_entries:[]},
    ];
    const atomView = window.KagentClaimReview.render(compound,project.path,
      {records:titles.map((title,i) => ({number:i+1,title}))},document.createElement("div"));
    const group = atomView.querySelector(".claim-atoms");
    check(group.textContent.includes("分句原文覆盖 1/2") &&
      group.querySelectorAll("li").length === 2 && group.querySelector("li:last-child").textContent.includes("缺少证据") &&
      atomView.querySelector(".claim-source").textContent.includes("1 · 甲地用电量下降") &&
      window.KagentClaimReview.notice(compound, project.path).textContent.includes("部分分句缺少证据"),
      "a compound sentence exposes its gap and attributes each passage to one clause");
    group.querySelector("button").click();
    check(group.querySelectorAll("li").length === 1 && group.textContent.includes("甲地用电量下降，乙地成本也下降") &&
      group.textContent.includes("缺少证据") && status.atoms.length === 2,
      "grouping adjacent clauses leaves the saved bindings and gaps intact");
    group.querySelector("button").click();
    check(group.querySelectorAll("li").length === 2, "reading groups can be separated again");
    check(cards.length === 2 && cards[0].textContent.includes("支持") && cards[0].textContent.includes("第 7 页") &&
      cards[0].textContent.includes("全文节选") && cards[0].textContent.includes("已截短") &&
      cards[0].querySelector("blockquote").textContent === "<strong>标签是引文的一部分</strong>" &&
      !cards[0].querySelector("blockquote strong") && cards[1].textContent.includes("相反") &&
      cards[1].textContent.includes("摘要") && cards[1].querySelector("blockquote").textContent === abstract &&
      cards[0].querySelector(".claim-conditions").textContent.includes("明确列出的条目") &&
      cards[1].querySelector(".claim-conditions").textContent.includes("此次记录的对象范围") &&
      details[0].textContent.includes("仅限已列出的条目"), "each conclusion shows conditions and comparable, literal support and counterevidence");
    details[1].querySelector("summary").click();
    check(details[1].open && details[1].textContent.includes("缺少可核对的原文依据") &&
      details[1].textContent.includes("主目录记录") && details[1].textContent.includes("缺少结果证据") && !details[1].querySelector("blockquote"),
      "bibliography-only claims expose the missing text without fabricating excerpts");
    const rowText = selector => selected()?.querySelector(selector)?.textContent ?? "";
    const wisp = () => selected()?.querySelector('[data-research-focus^="open-wisp-source:"]');
    const copyPage = () => selected()?.querySelector('[data-research-focus^="copy-source-page:"]');
    function citationFor(question, number) {
      const row = [...get("chat-log").querySelectorAll(".chat-turn")]
        .find(element => element.querySelector(".chat-user")?.textContent === question);
      const citation = [...(row?.querySelectorAll(".answer-prose .citation-jump") || [])]
        .find(element => element.textContent === `[${number}]`);
      check(citation, `find the real inline citation [${number}] in ${question}`);
      return citation;
    }
    async function cite(question, number) {
      const citation = citationFor(question, number);
      citation.click();
      await waitFor(() => selected()?.dataset.citationNumber === String(number) && selected().textContent.includes(question) &&
        selected().contains(document.activeElement), "the clicked citation selects its exact evidence row and reply");
      return citation;
    }
    async function back(citation) {
      const returnButton = await waitFor(() => [...selected().querySelectorAll("button")].find(button => button.textContent === "返回引用处"),
        "the original citation has a back action");
      returnButton.click();
      check(document.activeElement === citation, "returning from evidence restores focus to its original citation");
    }

    const exact = await cite(requestTitle, 2);
    check(rowText(".research-source-level").includes("全文节选") && rowText(".research-source-level").includes("已截短") &&
      rowText(".research-source-excerpt") === text && /\b7\b/u.test(rowText(".research-source-page")),
      "the original-evidence card shows the exact captured excerpt, known page and truncation");
    check(!selected().querySelector(".research-source-excerpt strong") && !selected().textContent.includes(unauthorized),
      "source evidence remains literal and does not show material from another project");
    check(wisp() && copyPage(), "the captured WispStudy source offers its pinned open and page-copy controls");
    wisp().click();
    await waitFor(() => calls.length === 1, "the pinned source invokes the desktop's scoped opener");
    check(calls[0].projectPath === project.path && calls[0].sessionId === 1 && calls[0].requestId === requestId &&
      calls[0].sourceId === 2 && Object.keys(calls[0]).length === 4,
      "the opener receives only the trusted project, session, answer and source IDs");
    rejectWisp = true;
    wisp().click();
    await waitFor(() => rowText(".research-source-status").includes("无法打开 WispStudy"), "opening failure leaves a safe recovery message");
    check(!selected().textContent.includes(deniedDetail) && !window.openedDois.length,
      "a failed native open does not render backend details or automatically take the user elsewhere");
    copyPage().click();
    await waitFor(() => copies.length === 1 && /\b7\b/u.test(copies[0]), "the stored page can still be copied");
    selected().querySelector(".doi-source").click();
    await waitFor(() => window.openedDois.at(-1) === "10.1234/modern-2", "the original verified DOI works as an explicit fallback");
    await back(exact);

    const book = await cite(requestTitle, 1);
    check(rowText(".research-source-level").includes("题录") && !selected().querySelector(".research-source-excerpt") && !wisp(),
      "catalog metadata and a DOI are not promoted to original text");
    await back(book);
    const abstractCitation = await cite(requestTitle, 3);
    check(rowText(".research-source-level").includes("摘要") && rowText(".research-source-excerpt") === abstract &&
      !rowText(".research-source-page") && !wisp() && !copyPage(), "an abstract remains an abstract without an inferred page or library action");
    await back(abstractCitation);

    const legacy = await cite(oldTitle, 2);
    check(rowText(".research-source-status").includes("暂无已保存的原文片段。") &&
      !selected().querySelector(".research-source-excerpt") && !wisp() && selected().querySelector(".doi-source"),
      "an older answer keeps its verified citation link without claiming that original text was saved");
    await back(legacy);
    const unrelated = citationFor(wrongTitle, 2);
    unrelated.click();
    const bibliography = await waitFor(() => document.activeElement?.closest(".answer-sources li"),
      "a source bound to another project keeps its original inline bibliography fallback");
    check(bibliography.closest(".chat-turn") === unrelated.closest(".chat-turn") && bibliography.value === 2 &&
      !get("research-evidence").textContent.includes(unauthorized) && !selected()?.textContent.includes(wrongTitle) && !wisp(),
      "typed evidence from a different project cannot grant access to its excerpt or its WispStudy record");
    bibliography.querySelector(".citation-return").click();
    check(document.activeElement === unrelated, "the fallback bibliography can return to the exact citation too");
    window.KagentNavigation.openWorkspace(otherProject);
    check(!get("chat-log").querySelector(".claim-review") && !get("chat-log").querySelector(".claim-jump"),
      "project switching immediately clears saved passages and claim controls, before history returns");
    await waitFor(() => historyReads.includes(otherProject.path) && !get("chat-model-toggle").disabled,
      "switching project reloads conversation evidence under its new project binding");
    await window.KagentChat.selectSession(null, 1);
    check(!get("research-evidence").textContent.includes(text) && !get("research-evidence").textContent.includes(unauthorized) && calls.length === 2,
      "a new session does not inherit previous citation text or navigation actions");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
};
