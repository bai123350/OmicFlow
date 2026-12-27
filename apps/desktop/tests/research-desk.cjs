module.exports = async function researchDesk() {
  const get = id => document.getElementById(id);
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const until = async (condition, message) => {
    for (let i = 0; i < 100; ++i) {
      if (condition()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(message);
  };
  const project = {name:"研究 A",path:"C:\\Research\\ProjectA"};
  const request = "fe2489e3-1889-497a-b34e-e4abbe350508";
  const runId = "f9992374-c52f-49f5-9715-936aaec84508";
  const id = "be269758-1219-439f-a151-bbf645af3664";
  const hash = "a".repeat(64);
  const scoped = {project:project.path,session_id:1};
  const run = {...scoped,run_id:runId,recipe:{name:"orders",script:"totals.R",host:"node",script_sha256:hash,
    root:"/data/private-path",inputs:{sample:"a.csv"}},input:"sample",params:{variant:"paired"},timeout_seconds:30,
    receipt:{status:"succeeded",metrics:{score:0},script_sha256:hash,input_sha256:"b".repeat(64),
      artifacts:[{name:"totals.csv",sha256:"c".repeat(64)}],stdout_tail:"sensitive raw output"}};
  const copied = [];
  Object.defineProperty(navigator,"clipboard",{configurable:true,value:{writeText:async value => copied.push(value)}});
  const invoke = window.__TAURI__.core.invoke;
  const writes = [];
  const disclosures = [];
  let saved = {revision:0,question:"",entries:[]};
  let hold, finish, conflict = false, fetchError = false;
  window.__TAURI__.core.invoke = async (cmd,args) => {
    if (cmd === "research_journal") {
      if (hold) return new Promise(resolve => {finish = resolve;});
      return structuredClone(saved);
    }
    if (cmd === "append_research_entry") {
      writes.push(args);
      if (conflict) throw Error("版本冲突");
      saved.entries.unshift({...args.entry,id:++saved.revision,created_at:"2026-02-12T01:02:03Z"});
      if (args.entry.kind === "question") saved.question = args.entry.text;
      return structuredClone(saved);
    }
    if (cmd === "registered_experiment_runs") {
      if (args.showScores && args.shownIds) { disclosures.push(args); return []; }
      if (fetchError) throw Error("暂时无法读取运行");
      return [run,{...run,run_id:"failed",receipt:{status:"failed",error:"input changed"}},
        {...run,session_id:77,run_id:"foreign",recipe:{name:"unrelated session"}}];
    }
    if (cmd === "hypothesis_plan_history") return [{...scoped,plan_id:"plan-id",phenomenon:"Observed variation"}];
    if (cmd === "experiment_recipes") return [];
    return invoke(cmd,args);
  };
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await until(() => window.KagentChat.sessionId === 1 && !get("chat-model-toggle").disabled,"open project");
    const titles = ["Article 1","Article 2","Article 3","<b>Title only</b>"];
    const urls = titles.map((_,i) => "https://doi.org/10.1234/example-" + (i+1));
    const literature = {user:"Verify sources",action:"research",mode:"model",request_id:request,evidence:[],source_urls:urls,
      answer:["科研回答 · 资料核验","Findings [1]","来源",...titles.flatMap((title,i) => ["["+(i+1)+"] "+title+" · 题录","DOI："+urls[i]])].join("\n"),
      desk_literature:{project:project.path,sources:titles.map((title,i) => ({id:i+1,level:"bibliography",title,urls:[urls[i]]}))},
      research_tool:{status:"succeeded",label:"PubMed",source_evidence:{project:project.path,
        sources:[{id:1,level:"bibliography",title:"<b>Title only</b>"}],claims:[]}}};
    window.turns.push(literature,
      {...literature,user:"Other project",request_id:"other",desk_literature:{project:"elsewhere",sources:[{id:1,title:"forbidden paper"}]}},
      {user:"Check materials",answer:"Results",action:"research",mode:"model",request_id:id,evidence:[],
        execution_trace:{elapsed_ms:100,steps:[{id:1,source:"model",label:"Model",state:"succeeded",output:"received",
          dispatch:{project:project.path,workflow:{name:"Workflow test",step_id:"a",title:"Compare",predecessor_outputs:[]},instructions:"Review carefully",reply:"Result"}}]}});
    get("chat-reload").click();
    await until(() => get("chat-log").textContent.includes("Findings") && !get("chat-model-toggle").disabled,"load evidence");
    const input = get("chat-question");
    input.value = "untouched chat draft";
    input.dispatchEvent(new Event("input",{bubbles:true}));
    const desk = get("research-desk");
    const checkAttention = (reason,text,truncated = false) => {
      const changed = {...literature,
        desk_literature:{project:project.path,sources:[{id:1,title:"Study",level:"abstract"}]},
        research_tool:{source_evidence:{project:project.path,sources:[{id:1,title:"Study",level:"abstract",text,truncated}]}}};
      const interrupted = {...window.turns.at(-1),agent_run:{stop_reason:reason}};
      const rows = window.KagentDeskRecords.collect({sessionId:1,projectPath:project.path},[changed,interrupted],[],[]);
      return [rows.get("workflow:"+id),rows.get("literature:"+request+"/1")];
    };
    const [stopped,missing] = checkAttention("user_stopped",null);
    const [failed,truncated] = checkAttention("model_error","Some text",true);
    const [complete,kept] = checkAttention("completed","Full abstract");
    check(stopped.attention && failed.attention && stopped.note.includes("未完成") && !complete.attention,
      "the last successful reply cannot hide a stop or a failed subsequent step");
    check(missing.attention && missing.note.includes("未留存") && truncated.attention &&
      truncated.note.includes("截断") && !kept.attention,"reading depth and retained source coverage differ");
    const incompleteSource = {id:1,title:"Study",level:"abstract",text:"No difference detected."};
    const gapTurn = {...literature,desk_literature:{project:project.path,sources:[incompleteSource]},
      research_tool:{source_evidence:{project:project.path,sources:[incompleteSource],
        claims:[{text:"The difference is significant [1].",missing_source_ids:[1],evidence:[]}]}}};
    const getGap = () => window.KagentDeskRecords.collect({sessionId:1,projectPath:project.path},[gapTurn],[],[])
      .get("literature:"+request+"/1");
    check(getGap().attention && getGap().note.includes("缺少原文依据"),
      "a readable abstract does not clear a recorded gap for a cited claim");
    gapTurn.research_tool.source_evidence.claims = [];
    gapTurn.claim_assessment = {claims:[],uncovered:true,unreviewed_ids:[1]};
    check(getGap().attention && getGap().note.includes("逐句核对"),
      "a host assessment also covers references omitted from the bounded review list");
    check(get("desk-toggle")?.checkVisibility(),"a project has a research desk next to the conversation");
    get("desk-toggle").click();
    const source = kind => desk.querySelector('[data-kind="'+kind+'"] .desk-link');
    await until(() => source("analysis") && source("workflow") && source("hypothesis") && source("literature"),"all four scoped record types");
    check(!desk.textContent.includes("unrelated session") && !desk.textContent.includes("forbidden paper") &&
      desk.textContent.includes("<b>Title only</b>") && !desk.querySelector("b") && desk.textContent.includes("题录") &&
      desk.textContent.includes("score") && desk.textContent.includes("input changed"),"scope, evidence depth, failures, and literal text");
    check(desk.scrollWidth <= desk.clientWidth + 1, "desk fits the viewport");
    check(disclosures.length>0 && disclosures.every(x=>x.projectPath===project.path&&x.sessionId===1&&
      x.shownIds.join()===runId),"record only visible verified scores in this chat");
    const beforeFilter=disclosures.length;
    check(get("chat-heading").textContent.includes("课题工作台"),"the current view is named in the header");
    check(get("desk-save").disabled,"a blank journal entry is disabled");
    get("desk-filter").value = "attention";
    get("desk-filter").dispatchEvent(new Event("change"));
    check(!source("workflow") && source("literature") && desk.textContent.includes("input changed") &&
      !desk.textContent.includes("score"),"only unresolved items and evidence gaps need review");
    get("desk-filter").value = "all";
    check(disclosures.length===beforeFilter,"filtering out measured rows must not expose scores");
    get("desk-filter").dispatchEvent(new Event("change"));
    check(disclosures.length===beforeFilter+1,"restored score row must be reported");
    const text = get("desk-text");
    const submit = () => {
      text.dispatchEvent(new Event("input",{bubbles:true}));
      get("desk-save").click();
    };
    get("desk-edit-question").click();
    text.value = "What explains the change?";
    submit();
    await until(() => get("desk-question").textContent.includes("What explains"),"save the study question");
    get("desk-kind").value = "observation";
    const fourth = desk.querySelectorAll('[data-kind="literature"] .desk-link')[3];
    fourth.click();
    source("analysis").click();
    text.value = "<img> observation 1";
    conflict = true;
    submit();
    await until(() => desk.textContent.includes("版本冲突"),"a conflicting edit is visible");
    check(text.value.includes("observation 1"), "write failure preserves the journal draft");
    conflict = false;
    get("desk-refresh").click();
    await until(() => !get("desk-save").disabled,"reload without losing links");
    submit();
    await until(() => get("desk-entries").textContent.includes("<img> observation 1"),"save an observation linked to two actual records");
    const last = writes.at(-1);
    check(last.expectedRevision === 1 && last.sessionId === 1 && last.projectPath === project.path &&
      last.entry.links.length === 2 && last.entry.links.some(link => link.id === runId) &&
      last.entry.links.some(link => link.id === request+"/4") && !get("desk-entries").querySelector("img") &&
      !window.chatRequests.length, "manual scoped provenance uses identifiers, never auto-sends or interprets markup");
    get("desk-edit-question").click();
    text.value = "A different question";
    submit();
    await until(() => get("desk-question").textContent === "A different question","update the question for later entries");
    const note = get("desk-entries").querySelectorAll("li")[1];
    check(note.querySelector(".desk-review"),"a saved entry can be reviewed with the linked evidence");
    note.querySelector(".desk-review summary").click();
    const summary = note.querySelector(".desk-review pre").textContent;
    check(!copied.length && summary.includes("What explains the change?") && !summary.includes("A different question") &&
      summary.includes("<img> observation 1") &&
      summary.includes(urls[3]) && !summary.includes(urls[0]) && summary.includes("仅题录") &&
      summary.includes(hash) && summary.includes("b".repeat(64)) && summary.includes("c".repeat(64)) &&
      summary.includes("totals.csv") && summary.includes("paired") && summary.includes("score") &&
      !summary.includes("sensitive raw output") && !summary.includes("private-path"),
      "review only the selected paper and run, without raw logs or file paths");
    note.querySelector(".desk-review button").click();
    await until(() => copied.length === 1,"copy only when requested");
    check(copied[0] === summary,"preview matches the copied review");
    const unavailable = window.KagentDeskRecords.collect({sessionId:1,projectPath:project.path},[],
      [{...run,receipt:{...run.receipt,script_sha256:"d".repeat(64)}}],[]);
    const unverified = window.KagentDeskReview.panel(last.entry,"观察","",unavailable).querySelector("pre").textContent;
    check(unverified.includes("待复核") && !unverified.includes("score") && !unverified.includes("totals.csv"),
      "a changed script cannot provide trusted metrics for the review");
    get("desk-entries").querySelector('[data-kind="literature"]').click();
    check(desk.hidden && document.activeElement.matches(".answer-sources li") && document.activeElement.value === 4 &&
      input.value === "untouched chat draft", "return to the source and keep the user's work");
    get("desk-toggle").click();
    await until(() => source("analysis"),"reopen analyses");
    desk.querySelector('article[data-kind="analysis"] .desk-jump').click();
    await until(() => document.activeElement.dataset.runId === runId,"navigate to the exact recorded run");
    get("experiment-close").click();
    get("desk-toggle").click();
    check(!window.chatRequests.length,"opening a run does not send a request to the model");
    input.value = "";
    input.dispatchEvent(new Event("input",{bubbles:true}));
    window.KagentChat.attachAssistant({kind:"workflow",id:"test",title:"Test"});
    get("desk-toggle").click();
    desk.querySelector('[data-desk-action="search"]').click();
    check(!input.value && document.activeElement === input,"search shortcut preserves a workflow-only draft");
    fetchError = true;
    get("desk-toggle").click();
    await until(() => desk.textContent.includes("暂时无法读取运行") && source("literature"),"isolate failed analysis reads from literature and journal");
    check(get("desk-entries").textContent.includes("observation 1") && !source("analysis"),
      "the journal keeps link labels when an original record is unavailable");
    get("desk-entries").querySelector(".desk-review summary").click();
    check(get("desk-entries").querySelector(".desk-review pre").textContent.includes("原记录不可用") &&
      !get("desk-entries").querySelector(".desk-review pre").textContent.includes(hash),"do not invent missing receipt data");
    hold = true;
    get("desk-refresh").click();
    await until(() => finish,"start a slow read");
    await window.KagentChat.selectSession(null,1);
    finish(saved);
    await new Promise(resolve => setTimeout(resolve,20));
    check(desk.hidden && !desk.textContent.includes("observation 1") && !text.value,"a stale load cannot reveal the prior study");
    await window.KagentChat.selectSession(1,window.KagentChat.sessionId);
    check(get("chat-log").textContent.includes("Review carefully"),"the original dispatch is visible in its own project");
    window.KagentNavigation.openWorkspace({name:"B",path:"C:\\Research\\B"});
    check(!get("chat-log").textContent.includes("Review carefully"),"remove dispatch before the other project history arrives");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch(error) {
    await fetch("/report",{method:"POST",body:String(error.stack || error)});
  }
};
