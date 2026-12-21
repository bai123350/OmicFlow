module.exports=async function studyValidation(){
  const get=id=>document.getElementById(id);
  const check=(ok,msg)=>{if(!ok)throw Error(msg);};
  const wait=async(fn,msg)=>{
    for(let i=0;i<140;i++){if(fn())return;await new Promise(r=>setTimeout(r,20));}
    throw Error(msg);
  };
  const project={name:"站点",path:"C:\\Research\\Chart"};
  const root=get("study-archive");
  const button=name=>[...root.querySelectorAll("button")].find(b=>b.textContent.startsWith(name));
  const hash="a".repeat(64);
  const common={digest:hash,created:"2026-02-12T01:00:00Z",session:1};
  const analysis={...common,id:5,origin:"run-x",kind:"analysis",peer:{entries:[],can_accept:[true]},data:{
    input:"stations",params:{scale:1},
    recipe:{name:"站点温度",root:"/private-path",environment_lock:{sha256:hash},script_sha256:hash},
    receipt:{status:"succeeded",input_sha256:hash,script_sha256:hash,environment:{sha256:hash},metrics:{effect:3},logs:"private-log",
      comparison:{groups:["A","B"],unit:"Celsius",sizes:[4,4],matrix_sha256:hash,samples_sha256:hash,table_sha256:hash,
        points:[{feature:"day",row:2,means:[15,18],variances:[6,6],effect:3,se:1.73205}]}}}};
  const plan={...common,id:6,origin:"plan",kind:"validation",data:{summary:"等待复算",predictions:["均值差相等"],template:{plan:6,plan_sha256:hash},evidence:[{version:5,locator:"receipt",digest:hash}]}};
  const result={active:1,revision:6,studies:[{id:1,title:"站点"}],versions:[plan,analysis],monitor:{},more:false};
  const calls=[];
  const invoke=window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke=async(name,args)=>{
    if(name==="research_journal")return {revision:0,question:"",entries:[]};
    if(["registered_experiment_runs","hypothesis_plan_history","experiment_recipes"].includes(name))return [];
    if(name!=="study_archive")return invoke(name,args);
    if(args.action){
      calls.push(args.action);
      if(args.action.op?.kind==="review") {
        const {claim,decision,reviewer,reason}=args.action.op;
        analysis.peer.entries.unshift({claim,decision,reviewer,reason,created:common.created,session:1});
      }
      if(args.action.op?.kind==="notice"){
        analysis.data.validation_warning=plan.data.validation_warning="暂停引用变更的记录";
      }
      result.revision++;
    }
    return structuredClone(result);
  };
  try{
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await wait(()=>window.KagentChat.sessionId===1&&!get("chat-model-toggle").disabled,"open project");
    get("desk-toggle").click();
    await wait(()=>button("分析与图表"),"analysis shortcut");
    button("分析与图表").click();
    root.querySelector(".study-point").click();
    const panel=root.querySelector(".study-plot pre");
    check(panel.textContent.includes("effects.csv · 第 2 行")&&panel.textContent.includes("run-x")&&panel.textContent.includes("n=4")&&panel.textContent.includes(hash),"chart points to row and fingerprints");
    const peer=root.querySelector(".peer-review");
    peer.open=true;
    const preview=peer.querySelector(".desk-review pre").textContent;
    check(preview.includes("stations") && preview.includes('"effect":3') &&
      !preview.includes("private-path") && !preview.includes("private-log"),"run preview omits raw logs and server paths");
    check(root.scrollWidth<=root.clientWidth+2,"narrow panel fits viewport");
    button("验证计划").click();
    button("导入并对照").closest("form").requestSubmit();
    await wait(()=>calls.length===1&&!root.inert,"import observation");
    check(calls[0].op.file==="observation-6.json"&&calls[0].id===1&&calls[0].op.plan===6&&calls[0].revision===6,"plan and version are bound");
    const review=root.querySelector(".peer-review form");
    review.elements.reviewer.value="River";
    review.elements.reason.value="Need original records";
    review.elements.decision.value="needs_evidence";
    review.requestSubmit();
    await wait(()=>calls.length===2&&!root.inert,"review run");
    check(calls[1].op.target===5 && calls[1].op.claim===null && calls[1].revision===7 &&
      root.querySelector(".peer-history").textContent.includes("River"),"run review is bound to the complete receipt");
    const form=root.querySelector('[data-version="5"] form');
    const inputs=form.querySelectorAll("input");
    inputs[0].value="Station log";
    inputs[1].value="unit correction";
    form.requestSubmit();
    await wait(()=>calls.length===3&&!root.inert,"report correction");
    check(calls[2].op.target===5 && calls[2].revision===8 && !root.querySelector(".study-plot")&&!button("导入并对照")&&root.querySelector(".study-brief").textContent.includes("暂停引用"),"withhold invalidated results and plans");
    check(!root.querySelector(".peer-review form") && !root.querySelector(".peer-review pre") &&
      root.querySelector(".peer-history").textContent.includes("River"),"keep only historical opinions after a correction");
    await fetch("/report",{method:"POST",body:"ok"});
  }catch(e){await fetch("/report",{method:"POST",body:String(e.stack||e)});}
};
