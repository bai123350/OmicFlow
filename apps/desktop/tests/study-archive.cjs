module.exports = async function studyArchive() {
  const get = id => document.getElementById(id);
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const until = async (condition, message) => {
    for (let attempt = 0; attempt < 120; attempt++) {
      if (condition()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(message);
  };
  const project = {name:"研究 A", path:"C:\\Research\\ProjectA"};
  const studies = [{id:2,title:"另一课题"}, {id:1,title:"已归档课题"}];
  const quote = "Observed <b>change</b>.";
  const supported = "旧会话中的观察 [7]。";
  const unsupported = "未经支持的解释 [12]。";
  const source = {id:7,level:"abstract",title:"Retained passage",urls:["https://doi.org/10.1234/archive"]};
  const missing = {id:12,level:"abstract",title:"Missing passage",urls:[]};
  const status = {missing_source_ids:[],supporting_source_ids:[],contrary_source_ids:[],truncated_source_ids:[],matched_entries:[]};
  const version = {
    id:24,session:88,kind:"literature",origin:"3e462c31-61fa-4723-82b1-ea15d8100301",
    created:"2026-02-12T01:02:03Z",digest:"a".repeat(64),
    peer:{entries:[],can_accept:[false,true]},
    data:{question:"Previous chat findings",sources:[source,missing],
      evidence:{project:project.path,sources:[{...source,text:quote},missing],claims:[
        {text:unsupported,missing_source_ids:[12],evidence:[]},
        {text:supported,missing_source_ids:[],evidence:[{source_id:7,relation:"supports",quote}]}
      ]},
      assessment:{uncovered:true,unreviewed_ids:[],claims:[
        {...status,missing_source_ids:[12]},
        {...status,supporting_source_ids:[7],matched_entries:[0]}
      ]}}
  };
  const previous = {...version,id:19,digest:"b".repeat(64),data:{question:"Earlier revision",sources:[missing]}};
  const broken = {...version,id:31,digest:"c".repeat(64),data:{damaged:true}};
  const requests = [];
  let active = 1, revision = 24, hold = false, release;
  const invoke = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = async (cmd,args) => {
    if (cmd === "research_journal") return {revision:0,question:"",entries:[]};
    if (["registered_experiment_runs","hypothesis_plan_history","experiment_recipes"].includes(cmd)) return [];
    if (cmd !== "study_archive") return invoke(cmd,args);
    requests.push(structuredClone(args));
    if (args.action?.action === "select") active = args.action.id;
    if (hold) {
      hold = false;
      return new Promise(resolve => { release = resolve; });
    }
    if (active === 2) return {studies,active,revision:31,versions:[broken],more:false};
    if (args.action?.op?.kind === "review") {
      const {claim,reviewer,decision,reason} = args.action.op;
      const entry = {claim,reviewer,decision,reason,created:"2026-02-14T09:00:00Z",session:args.sessionId};
      if(JSON.stringify(entry)!==JSON.stringify(version.peer.entries[0])){
        version.peer = {...version.peer,entries:[entry,...version.peer.entries]};
        revision++;
      }
    }
    return structuredClone({studies,active,revision,versions:args.before === 24 ? [previous] : [version],
      more:args.history && args.before == null});
  };

  try {
    await projectDocument();
    const projection = window.KagentStudyView;
    const empty = structuredClone(version);
    empty.data = {status:"no_results",sources:null,evidence:null};
    check(projection.brief(empty).includes("本次检索未命中"),"never reuse a previous hit for an empty search");
    const mismatched = structuredClone(version);
    mismatched.data.evidence.sources[0].title = "Retained";
    check(!projection.sources(mismatched)[0].text,"a short matching prefix cannot identify a source");
    const longTitle = "研".repeat(166);
    mismatched.data.sources[0].title = longTitle+"究";
    mismatched.data.evidence.sources[0].title = longTitle;
    check(projection.sources(mismatched)[0].text===quote,"match exact UTF-8 clipping at the host title boundary");
    mismatched.data.evidence.sources.push({...source,title:"Other"});
    check(!projection.sources(mismatched)[0].text,"ambiguous IDs cannot carry a quotation");
    window.KagentNavigation.openWorkspace(project);
    await until(() => window.KagentChat.sessionId === 1 && !get("chat-model-toggle").disabled,"open project");
    const root = get("study-archive");
    const find = selector => root.querySelector(selector);
    const button = label => [...root.querySelectorAll("button")].find(b => b.textContent === label);
    const brief = () => find(".study-brief")?.textContent || "";
    get("desk-toggle").click();
    await until(() => brief().includes(supported),"open a saved claim from an earlier conversation");
    check(requests.some(r => r.projectPath === project.path && r.sessionId === 1 && !r.history) &&
      !brief().includes(unsupported) && brief().includes("缺少支持原句") && brief().includes("部分正文缺少逐句依据"),
      "brief keeps gaps and never promotes a missing quotation");
    get("study-versions").querySelector("summary").click();
    const record = find('[data-version="24"]');
    record.querySelector("summary").click();
    const claims = record.querySelectorAll(".study-claim");
    check(record.textContent.includes("会话 88") && record.textContent.includes(version.digest) &&
      record.textContent.includes(version.origin) && claims.length === 2 &&
      claims[0].querySelector(".desk-warning") && !claims[0].querySelector("blockquote") &&
      claims[1].querySelector("blockquote").textContent === "[7] " + quote && !record.querySelector("b"),
      "the original run, literal passage and per-claim gaps remain distinguishable");
    const paper = record.querySelector('[data-source="7"]');
    paper.querySelector("summary").click();
    check(paper.textContent.includes(source.urls[0]) && paper.textContent.includes(quote) &&
      record.querySelector('[data-source="12"]').textContent.includes("未留存可读原文"),
      "an abstract label cannot stand in for missing text");

    const forms = [...claims].map((claim,i) => {
      const review = claim.querySelector("details.peer-review");
      review.querySelector("summary").click();
      const form = review.querySelector("form");
      const decision = form.querySelector('select[name="decision"]');
      check(review.open && decision.value === "" &&
        decision.querySelector('[value="accept"]').disabled === (i === 0) &&
        !decision.querySelector('[value="needs_evidence"]').disabled &&
        !decision.querySelector('[value="reject"]').disabled,
        "each claim starts undecided and missing evidence prevents acceptance only");
      return form;
    });
    const reviewer = "复核人甲", reason = "已核对 <em>原句</em> 和来源。";
    forms[0].elements.reason.value="待补证的草稿";
    const form = forms[1];
    for (const [name,value] of Object.entries({reviewer,decision:"accept",reason})) {
      const field = form.elements.namedItem(name);
      field.value = value;
      field.dispatchEvent(new Event("input",{bubbles:true}));
      field.dispatchEvent(new Event("change",{bubbles:true}));
    }
    form.querySelector('button[type="submit"]').click();
    await until(() => revision === 25 && !root.inert,"save the supported claim review");
    const sent = requests.find(r => r.action?.op?.kind === "review");
    const {action,op} = sent.action;
    check(sent.projectPath === project.path && sent.sessionId === 1 && action === "validate" &&
      sent.action.id === 1 && sent.action.revision === 24 && op.target === 24 &&
      op.digest === version.digest && op.claim === 1 && op.reviewer === reviewer &&
      op.decision === "accept" && op.reason === reason,
      "bind the review to the current study and session, archived version, digest and zero-based claim");
    const updated = find('[data-version="24"]');
    const [gap,reviewed] = updated.querySelectorAll(".study-claim");
    check(get("study-versions").open && updated.open && reviewed.textContent.includes(reviewer) &&
      reviewed.textContent.includes(reason) && !reviewed.querySelector("em") &&
      !gap.textContent.includes(reason) && !gap.textContent.includes(reviewer) && gap.querySelector(".desk-warning"),
      "keep the reviewed record open and render the literal review only beside its claim");
    const preview=reviewed.querySelector(".peer-review .desk-review pre").textContent;
    check(preview.includes(version.digest) && preview.includes(quote) && preview.includes(source.urls[0]) &&
      !preview.includes(unsupported) && !preview.includes(reviewer) && !preview.includes(reason) && !preview.includes(version.data.question) &&
      !preview.includes(project.path) && gap.querySelector("textarea").value==="待补证的草稿",
      "a fresh invitation has only the selected evidence and saving preserves other drafts");
    form.elements.reviewer.value=reviewer;
    form.elements.decision.value="accept";
    form.elements.reason.value=reason;
    form.requestSubmit();
    await until(()=>!root.inert && reviewed.textContent.includes("未重复保存"),"report an unchanged review");
    check(revision===25 && form.elements.reason.value===reason,"duplicates do not clear the draft");

    button("包含历史版本").click();
    await until(() => button("更早记录") && !root.inert,"load previous revisions");
    button("更早记录").click();
    await until(() => find('[data-version="19"]') && !root.inert,"read older archive page");
    check(requests.some(r => r.history && r.before === 24) && find('[data-version="24"]') &&
      brief().includes(supported) && get("study-versions").open,
      "paging uses the version cursor and does not replace the current brief");

    const select = find("select");
    select.value = "2";
    select.dispatchEvent(new Event("change"));
    await until(() => brief().includes("内容校验失败") && !root.inert,"switch to the other study");
    check(requests.some(r => r.action?.action === "select" && r.action.id === 2 && r.before == null) &&
      !root.textContent.includes(supported) && !find('[data-version="19"]') && !find(".study-claim"),
      "a damaged version cannot reuse evidence from the previous study");

    await until(() => !get("desk-refresh").disabled,"enable refresh");
    hold = true;
    get("desk-refresh").click();
    await until(() => release,"delay archive response");
    await window.KagentChat.selectSession(null,1);
    await until(() => window.KagentChat.sessionId !== 1 && !get("chat-model-toggle").disabled,"switch conversations");
    check(!root.textContent && get("research-desk").hidden,"a closed desk clears its archive");
    get("desk-toggle").click();
    await until(() => brief().includes("内容校验失败") && !root.inert,"new session archive loaded");
    release({studies,active:1,revision:24,versions:[version],more:false});
    await new Promise(resolve => setTimeout(resolve,20));
    check(brief().includes("内容校验失败") && !root.textContent.includes(supported) &&
      find("select").value === "2" && !window.chatRequests.length,
      "a late response cannot change the new conversation or trigger research");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch (error) {
    await fetch("/report",{method:"POST",body:String(error.stack || error)});
  }
};
