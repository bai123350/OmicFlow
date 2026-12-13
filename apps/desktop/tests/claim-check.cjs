module.exports = async function checkClaimFollowup() {
  const get = id => document.getElementById(id);
  const check = (condition, message) => { if (!condition) throw Error(message); };
  async function waitFor(fn, message) {
    for (let i = 0; i < 150; i++) {
      const value = fn();
      if (value) return value;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(message);
  }
  const project = {name:"结论核查",path:"C:\\Research\\ClaimChecks"};
  const other = {name:"另一项目",path:"C:\\Research\\OtherChecks"};
  const first = "方法可用于这组样本 [1]。", second = "换一个场景也能复现 [1]。";
  const source = "该组样本均来自同一地点。", doi = "https://doi.org/10.1234/claim-check";
  const main = {user:"梳理方法的适用范围",request_id:"6ab74e99-cf0a-44cb-b877-afc8394c0841",mode:"model",action:"research",
    answer:["科研回答 · 资料核验", first + second, "来源", "[1] 初始研究", "DOI：" + doi].join("\n"), source_urls:[doi],
    research_tool:{label:"PubMed",status:"succeeded",source_evidence:{project:project.path,
      sources:[{id:1,title:"初始研究",level:"abstract",text:source}],claims:[
        {text:first,evidence:[{source_id:1,relation:"supports",quote:source}]},
        {text:second,evidence:[],missing_source_ids:[1]},
      ]}}};
  const old = {...main,user:"旧版综述",request_id:undefined,
    research_tool:{...main.research_tool,status:"failed"},
    execution_trace:{elapsed_ms:900,steps:[{id:5,source:"research",label:"PubMed MCP · 查题录 · 第 5 批",
      state:"failed",output:"PubMed MCP 工具 get_article_metadata 无法完成本次查询。"}]}};
  const reads = [], runs = [], links = [], histories = [], saved = new Map();
  const native = window.__TAURI__.core.invoke;
  const quoted = "<i>样本中出现相反结果</i>。";
  const result = {verdict:"mixed",summary:"两种场景的观测方向不同。",counterevidence_gain:{contradicts:[2],incomparable:[4]},queries:[
    {provider:"pubmed",purpose:"neutral",query:"paired sample",returned:2},
    {provider:"arxiv",purpose:"counterevidence",query:"negative sample",returned:2},
  ],sources:[
    {title:"原研究",level:"abstract",excerpt:source,quote:source,relation:"supports",condition:"同一地点",
      previously_seen:true,new_evidence:true,query_indices:[1],url:"https://pubmed.ncbi.nlm.nih.gov/257/",pmid:"257"},
    {title:"复现实验",level:"abstract",excerpt:"在外部样本里"+quoted,quote:quoted,relation:"contradicts",url:"https://arxiv.org/abs/2501.12345",query_indices:[2]},
    {title:"只有题录的文献",level:"bibliography",quote:"不能作为引文的伪造文字",relation:"supports",query_indices:[1]},
    {title:"儿童队列",level:"abstract",excerpt:"本研究只招募儿童。",quote:"本研究只招募儿童。",condition:"只招募儿童",relation:"incomparable",query_indices:[2]},
  ]};
  window.__TAURI__.core.invoke = async (name,args) => {
    if (name === "chat_history") histories.push(args?.projectPath);
    if (name === "claim_check_history") {
      reads.push(args.target);
      return saved.get(JSON.stringify(args.target)) || [];
    }
    if (name === "run_claim_check") return new Promise((resolve,reject) => runs.push({...args,reject,
      complete(record) {
        record.request_id = args.requestId;
        const key = JSON.stringify(args.target);
        saved.set(key,[record,...(saved.get(key) || [])]);
        resolve(record);
      }}));
    if (name === "open_pubmed_record") { links.push(args); return; }
    if (name === "read_literature_summary" && args.projectPath === project.path) return {
      title:"总结",path:null,file_error:null,markdown:"# 总结\n\n"+first+second,
    };
    return native(name,args);
  };
  function reply(user) {
    return [...get("chat-log").querySelectorAll(".chat-turn")].find(row => row.querySelector(".chat-user")?.textContent === user);
  }
  async function expand(row, index) {
    const detail = row.querySelectorAll(".claim-review > details")[index];
    detail.open = true;
    const box = detail.querySelector(".claim-check");
    await waitFor(() => !box.querySelector("button").disabled, "load just this selected conclusion");
    return box;
  }
  try {
    await projectDocument();
    let sessionsReady = false, listing = false;
    const service = window.__TAURI__.core.invoke;
    window.__TAURI__.core.invoke = (name, args) => {
      if (name === "chat_sessions" && !sessionsReady) {
        listing = true;
        return Promise.resolve([]);
      }
      return service(name, args);
    };
    const listed = active => document.dispatchEvent(new CustomEvent("kagent:sessions-listed",{detail:{active,multiple:false}}));
    listed(null);
    window.KagentNavigation.openWorkspace(project);
    window.turns.push(main, old);
    await waitFor(() => listing, "start session discovery");
    await new Promise(resolve => setTimeout(resolve, 0));
    check(!reply(main.user) && get("chat-clear").disabled, "never display or clear an unbound transcript");
    sessionsReady = true;
    listed(1);
    await waitFor(() => histories.includes(project.path) && window.KagentChat.sessionId === 1 && !get("chat-model-toggle").disabled, "current project session");
    check(reply(main.user).querySelector(".claim-check:not([hidden])"), "session discovery binds the claim to the loaded transcript");
    await window.KagentChat.selectSession(1, 1);
    check(reads.length === 0, "closed claims do not fetch history or consume a search");
    const row = reply(main.user);
    const partial = reply(old.user);
    const themeRoot = document.documentElement;
    const previousTheme = themeRoot.dataset.theme;
    for (const theme of ["dark", "light"]) {
      themeRoot.dataset.theme = theme;
      const color = node => getComputedStyle(node).color;
      const bodyInk = color(row.querySelector(".answer-prose"));
      check(color(partial.querySelector(".answer-prose")) === bodyInk &&
        color(partial.querySelector(".claim-jump")) === bodyInk &&
        color(partial.querySelector('[data-state="failed"] .agent-trace-state')) !== bodyInk,
        "a failed research step retains a distinct status while the synthesis and claims use normal text in " + theme);
    }
    if (previousTheme === undefined) delete themeRoot.dataset.theme;
    else themeRoot.dataset.theme = previousTheme;
    const box = await expand(row, 1);
    check(reads.length === 1 && runs.length === 0 && box.querySelector(".claim-check-hint").textContent.includes("最多检索两次"),
      "opening the claim discloses external sources and loads only its saved attempts");
    box.querySelector("button").click(); box.querySelector("button").click();
    const query = await waitFor(() => runs[0], "start the bounded claim search");
    check(runs.length === 1 && box.querySelector("[role=status]").textContent.includes(second) &&
      !box.querySelector("[role=status]").textContent.includes(first), "pending status names the chosen claim and blocks a second click");
    check(query.target.sourceRequestId === main.request_id && !("answer" in query.target) && !("question" in query.target) &&
      query.target.project === project.path && query.target.sessionId === 1 && query.target.claimIndex === 1 &&
      query.target.claimText === second, "bind the host request to exactly one original claim and receipt");
    query.complete({status:"completed",result});
    await waitFor(() => box.textContent.includes("证据混合"), "display the completed assessment");
    check(box.textContent.includes("实际检索 2 次") && box.textContent.includes("收录 4 条来源") &&
      box.textContent.includes("反证检索独有论文") && box.textContent.includes("相反结果 1 篇") &&
      box.textContent.includes("条件不可比 1 篇") && box.textContent.includes("只招募儿童") &&
      box.textContent.includes("原综述已收录") && box.textContent.includes("同一地点") &&
      box.textContent.includes("查找反证") && !box.textContent.includes("不能作为引文的伪造文字") &&
      [...box.querySelectorAll("blockquote")].some(b => b.textContent === quoted) && !box.querySelector("blockquote i"),
      "report actual search counts, both relations and anchored literal text, including bibliographic limits");
    box.querySelector(".doi-source").click();
    await waitFor(() => links[0]?.pmid === "257", "a checked citation uses the trusted PubMed opener");
    check(row.querySelector(".claim-review > details:nth-of-type(2) > summary").textContent === second &&
      row.querySelector(".answer-prose").textContent.includes(first + second), "the original conclusion remains beside its supplemental check");

    const summaryButton = await waitFor(() => row.querySelector(".literature-summary-open:not([hidden])"), "summary is available");
    summaryButton.click();
    const docBox = await expand(get("literature-summary-document"),1);
    check(docBox.textContent.includes("证据混合") && runs.length === 1, "reopening the same claim in the document restores its saved assessment");
    get("literature-summary-close").click();
    listed(2);
    check(box.hidden && !box.textContent.includes("证据混合"), "a session change immediately removes the old supplement before history reloads");
    listed(1);
    const restored = await waitFor(() => window.KagentChat.sessionId === 1 && reply(main.user), "reload the original transcript");
    const restoredBox = await expand(restored, 1);
    await waitFor(() => !restoredBox.hidden && restoredBox.textContent.includes("证据混合"), "the original session restores only its matching attempt");
    check(runs.length === 1, "restoring the check does not run another search");

    const baseline = await expand(restored,0);
    baseline.querySelector("button").click();
    const failed = await waitFor(() => runs[1], "claims with existing evidence can also be checked");
    failed.complete({status:"failed",error:"服务暂不可用",result:null});
    await waitFor(() => baseline.textContent.includes("服务暂不可用"), "display failed attempt separately");
    baseline.querySelector("button").click();
    const retry = await waitFor(() => runs[2], "retry failed check");
    check(retry.requestId !== failed.requestId && retry.target.claimIndex === 0 && !baseline.textContent.includes("证据混合"),
      "retry a recorded failure for the same claim without reusing another claim's assessment");
    retry.complete({status:"completed",result:{verdict:"unresolved",summary:"资料不足",sources:[],queries:[]}});
    await waitFor(() => baseline.textContent.includes("证据不足") && baseline.textContent.includes("服务暂不可用"), "retain prior failed attempts");

    const legacyBox = await expand(reply(old.user),1);
    legacyBox.querySelector("button").click();
    const legacy = await waitFor(() => runs[3], "check the older receipt without an ID");
    check(legacy.target.sourceRequestId === null && legacy.target.question === old.user && legacy.target.answer === old.answer &&
      legacy.target.claimText === second && legacy.target.sessionId === 1, "older messages bind by exact original question and answer");
    window.KagentNavigation.openWorkspace(other);
    await waitFor(() => histories.includes(other.path) && !get("chat-model-toggle").disabled &&
      !get("chat-log").querySelector(".claim-check"), "switching project removes the prior evidence");
    await window.KagentChat.selectSession(null,1);
    legacy.complete({status:"completed",result:{...result,summary:"飞入另一会话的文本"}});
    await new Promise(resolve => setTimeout(resolve, 25));
    check(!document.body.textContent.includes("飞入另一会话的文本"), "late results cannot appear in a different project or session");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch (error) {
    await fetch("/report",{method:"POST",body:String(error.stack || error)});
  }
};
