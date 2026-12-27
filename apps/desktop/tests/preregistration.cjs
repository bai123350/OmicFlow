module.exports = async function preregistration() {
  const project = {name:"气温调查", path:"C:\\temperature"};
  const original = window.__TAURI__.core.invoke;
  const plans = [], starts = [];
  const checks=[];
  let bound=null;
  const recipe = {name:"temperature", host:"lab", script:"compare.py", script_sha256:"a".repeat(64),
    inputs:{year1:"1.csv", year2:"2.csv"}, parameters:{mode:["mean","max"]}, max_seconds:60};
  window.__TAURI__.core.invoke = async (name,args) => {
    if (name === "experiment_recipes") return [recipe];
    if (args?.projectPath === project.path && args?.sessionId === 1) {
      if (name === "research_protocols") return structuredClone(plans);
      if (name === "registered_experiment_runs") return [{run_id:"trial0",recipe,input:"year1",project:project.path,
        session_id:1,receipt:{status:"succeeded"}}];
      if (name === "research_sample_overlap") {
        const q=args.request;
        checks.push(q);
        const dataset={run_id:q.run_id||"",input:"year1",manifest:{labels:q.declaration?.labels||
          {column:"subject_id",namespace:"registry",version:"1",source:"primary",purpose:"train"},
          subjects:3,sha256:"a".repeat(64)},references:["v2 · Findings · summary.csv"]};
        return {dataset,comparisons:[3,1,0,null].map((overlap,i)=>({dataset:{...dataset,run_id:"prior-"+i},baseline:i===0,overlap})),
          disjoint:1,unknown:1,overlap:2,manuscript_available:true};
      }
      if (name === "register_research_protocol") {
        bound=args.samples;
        plans.unshift({sequence:plans.length+1,run_id:"trial"+plans.length,body:args.body,created:2000,
          state:"reserved",digest:"b".repeat(64),values:[]});
        return plans[0];
      }
      if (name === "start_registered_experiment") {
        starts.push(args);
        Object.assign(plans[0],{state:"within",values:[0.1],input_sha256:"a".repeat(64),
          exposure:{classification:"exploratory",total:1,current:{locked:[4,100]},related:[{id:"trial-older",prior:true,events:{shown:[3,100]}}]}});
        return {};
      }
    }
    return original(name,args);
  };
  const find = s => document.querySelector('[data-page="preregistration"] '+s);
  const waitFor = async (selector) => {
    for (let n=0;n<80;n++) {
      if (find(selector)) return find(selector);
      await new Promise(resolve => setTimeout(resolve,25));
    }
    throw Error("Missing control "+selector);
  };
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1,1);
    window.OmicFlowLab.open("preregistration");
    await waitFor('[name="title"]');
    for (const [key,value] of Object.entries({title:"<img src=x>",controls:"annual",metric:"diff",unit:"°C",target:0,tolerance:0.1})) {
      find('[name="'+key+'"]').value=value;
    }
    find('[data-action="lock"]').click();
    const run = await waitFor('[data-action="start"]:enabled');
    if (starts.length || plans[0].body.metrics[0].target!==0 || plans[0].body.params.mode!=="mean" || find("img"))
      throw Error("Lock must be append-only, inert and text-only");
    run.click();
    const compare=await waitFor('[data-action="independent"]:enabled');
    if(!find('[data-exposure="exploratory"]')?.textContent.includes("trial-older"))throw Error("missing exposure timeline");
    if (starts.length!==1 || starts[0].requestId!=="trial0" || starts[0].expectedRecipe.script_sha256!==recipe.script_sha256)
      throw Error("Explicit dispatch must bind the reserved ID and expected recipe");
    const attach=container=>{
      const files=new DataTransfer();
      files.items.add(new File(["\uFEFFsubject_id\r\nPRIVATE-1\r\n"],"cohort.csv"));
      container.querySelector('[name="roster"]').files=files.files;
      container.querySelector('[name="namespace"]').value="registry";
      container.querySelector('[name="data-version"]').value="v2";
    };
    find('[data-action="choose-roster"]').click();
    const save=await waitFor('[data-action="record-roster"]');
    attach(save.closest("article"));
    save.click();
    for (let i=0;i<50&&!checks.length;i++) await new Promise(resolve=>setTimeout(resolve,10));
    if(checks[0]?.run_id!=="trial0" || checks[0]?.declaration.content!=="\uFEFFsubject_id\r\nPRIVATE-1\r\n")
      throw Error("Roster registration must preserve exact UTF-8 bytes");
    const preview=find('[data-action="preview-overlap"]');
    const box=preview.closest("details");
    attach(box);
    preview.click();
    for(let i=0;i<50&&!box.textContent.includes("未知 1");i++) await new Promise(resolve=>setTimeout(resolve,10));
    if(!["重叠 3 个个体","重叠 1 个个体","重叠 0 个个体","未知 1","已核对无交集 1","summary.csv"].every(t=>box.textContent.includes(t))||
        box.textContent.includes("PRIVATE-1")||checks.at(-1).baseline_id!=="trial0")
      throw Error("Separate 3,1,0 and unknown overlap results without exposing the ID");
    const previous=find('[data-action="read-roster"]').closest("article");
    const prior=checks.length;
    save.click();
    for(let i=0;i<50&&checks.length===prior;i++) await new Promise(resolve=>setTimeout(resolve,10));
    if(box.textContent.includes("重叠 3 个个体")||!box.textContent.includes("重新核对")||!previous.textContent.includes("已核对无交集 1"))
      throw Error("A new declaration invalidates old comparison views");
    compare.click();
    await waitFor('[data-kind="independent"]');
    if(bound?.labels.purpose!=="validation" || bound.labels.version!=="v2" || JSON.stringify(plans).includes("PRIVATE-1"))
      throw Error("Keep raw data out of the protocol and execution packet");
    if (plans[0].body.baseline_id!=="trial0" || plans[0].body.input!=="year2" || starts.length!==1)
      throw Error("Validation must reserve a fresh ID and alternate input without dispatch");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch(error) {
    await fetch("/report",{method:"POST",body:String(error.stack||error)});
  }
};
