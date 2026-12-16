module.exports = async function studyDiscovery() {
  const get = id => document.getElementById(id);
  const check = (ok, why) => { if (!ok) throw Error(why); };
  const until = async (condition, why) => {
    for (let i = 0; i < 140; i++) {
      if (condition()) return;
      await new Promise(resolve => setTimeout(resolve,20));
    }
    throw Error(why + " · " + get("study-archive").textContent.slice(0,500));
  };
  const project = {name:"项目 A", path:"C:\\Research\\DiscoveryA"};
  const matrix = "c".repeat(64), samples = "d".repeat(64);
  const topic = "rainfall";
  const actions = [], starts = [];
  const calls = window.__TAURI__.core;
  const invoke = calls.invoke;
  let state = "idle", origin;
  const record = {
    question:topic,summary:"得到候选文献和一份本地矩阵。",status:"partial",
    budget:{used_pages:3,max_pages:3},duplicates:1,exclusions:[],
    searches:[
      {lane:"primary",database:"crossref",status:"ok",returned:1,query:topic,has_more:true},
      {lane:"counter",database:"openalex",status:"empty",returned:0,query:topic+" alternative explanation",excluded_retracted:1,omitted:0},
      {lane:"dataset",database:"datacite",status:"failed",returned:0,query:topic,reason:"该页超时"}
    ],
    papers:[{title:"Fixture <em>report</em>",databases:["crossref"],lanes:["primary"],
      level:"bibliography",url:"https://doi.org/10.1234/weather",sources:[
        {search:1,database:"crossref",record:{url:"https://doi.org/10.1234/weather"}}
      ]}],
    datasets:[
      {title:"Repository only",eligibility:"metadata_only",independence:"unknown",databases:["zenodo"],
        reasons:["仅有仓储元数据"],url:"https://zenodo.org/records/33"},
      {title:"Rejected local files",eligibility:"blocked",independence:"unknown",databases:["local"],
        reasons:["分组与批次未充分交叉"],matrix_sha256:samples,samples_sha256:matrix},
      {title:"Station records",eligibility:"exploratory",independence:"overlap",databases:["local"],
        reasons:["与本地其他候选有重复个体"],matrix_sha256:matrix,samples_sha256:samples,
        quality:{samples:8,subjects:8,batches:2,groups:2,features:3}}
    ]
  };
  calls.invoke = async (name,args) => {
    if (name==="research_journal") return {revision:0,question:"",entries:[]};
    if (["registered_experiment_runs","hypothesis_plan_history","experiment_recipes"].includes(name)) return [];
    if (name==="start_matched_comparison") {
      starts.push(structuredClone(args));
      const lock = {inputs:{observations:matrix},companions:{samples:starts.length===1?matrix:samples}};
      return {run_id:args.requestId,project:project.path,session_id:1,input:"observations",recipe:{environment_lock:lock}};
    }
    if (name!=="study_archive") return invoke(name,args);
    if (args.action) {
      actions.push(structuredClone(args));
      check(args.action.action==="discover","the form should only submit discovery");
      state="queued";
      origin=args.action.request;
    }
    const revision = state==="idle"?17:state==="queued"?18:19;
    const data = state==="queued"?{pending:true,question:topic,summary:"等待来源回执。"}:record;
    return structuredClone({
      active:7,studies:[{id:7,title:"降雨记录"}],revision,more:false,
      monitor:{search:state==="queued"?"queued":null,paused:false,pending:false},
      versions:state==="idle"?[]:[{id:revision,kind:"discovery",origin,session:1,
        digest:"e".repeat(64),created:"2026-03-01T02:00:00Z",data}]
    });
  };

  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await until(() => window.KagentChat.sessionId===1 && !get("chat-model-toggle").disabled,"open project");
    get("desk-toggle").click();
    const root=get("study-archive");
    const button=text=>[...root.querySelectorAll("button")].find(b=>b.textContent===text);
    const group=text=>[...root.querySelectorAll("summary")].find(s=>s.textContent.startsWith(text))?.parentElement;
    await until(()=>get("study-topic")&&!root.inert,"show public topic field");
    const input=get("study-topic");
    input.value="  "+topic+"  ";
    input.dispatchEvent(new Event("input",{bubbles:true}));
    input.form.querySelector("button[type=submit]").click();
    await until(()=>root.textContent.includes("等待检索")&&!root.inert,"show queued state");
    const sent=actions[0];
    check(actions.length===1 && sent.sessionId===1 && sent.projectPath===project.path &&
      sent.action.id===7 && sent.action.revision===17 && sent.action.question===topic &&
      /^[0-9a-f-]{36}$/.test(origin),"bind the public topic to one project, study, session and revision");
    check(get("study-topic").form.querySelector("button[type=submit]").disabled &&
      !starts.length&&!window.chatRequests.length,"queueing performs no computation or model request");
    state="finished";
    await until(()=>!get("desk-refresh").disabled,"wait for desk refresh");
    get("desk-refresh").click();
    await until(()=>button("检索与数据 · v19")&&!root.inert,"show completed discovery");
    button("检索与数据 · v19").click();
    const search=group("检索记录"),papers=group("候选文献"),data=group("数据准入");
    check(get("study-versions").open && root.querySelector('[data-version="19"]').open,
      "jump to the discovery that returned the receipt");
    check(search.textContent.includes("3/3") && search.textContent.includes("还有下一页") &&
      search.textContent.includes("rainfall alternative explanation") && search.textContent.includes("该页超时") &&
      search.textContent.includes("撤回排除") && search.textContent.includes("零命中"),
      "preserve actual query, coverage, failures, exclusions and empty results");
    check(papers.textContent.includes("Fixture <em>report</em>") && !papers.querySelector("em") &&
      papers.textContent.includes("https://doi.org/10.1234/weather"),"render the literal source and its locator");
    const runLabel="运行已锁定的两组比较";
    const runs=[...data.querySelectorAll("button")].filter(b=>b.textContent===runLabel);
    check(data.textContent.includes("分组与批次") && data.textContent.includes("存在重叠") &&
      data.textContent.includes("仅元数据") && runs.length===1 && !starts.length,
      "only the admitted local pair can offer a locked calculation");
    const run=runs[0], box=run.closest("details");
    box.open=true;
    check(box.textContent.includes("Station records")&&box.textContent.includes(matrix)&&box.textContent.includes(samples),
      "the button is attached to the admitted matrix and sample hashes");
    run.click();
    await until(()=>!run.disabled&&box.textContent.includes("比较回执与输入或会话不一致"),
      "reject a response with a mismatching companion digest");
    check(starts.length===1&&run.isConnected,"a rejected receipt must not refresh the study as successful");
    run.click();
    await until(()=>starts.length===2&&!run.isConnected,"retry with the correct locked receipt");
    check(starts.every(a=>a.studyId===7 && a.projectPath===project.path && a.sessionId===1 &&
      a.matrixSha===matrix && a.samplesSha===samples && !a.voiceId && a.requestId===starts[0].requestId) &&
      starts[0].requestId!==origin && /^[0-9a-f-]{36}$/.test(starts[0].requestId) &&
      actions.length===1 && !window.chatRequests.length,"use a stable comparison ID without resubmitting discovery");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch (error) {
    await fetch("/report",{method:"POST",body:String(error.stack||error)});
  }
};
