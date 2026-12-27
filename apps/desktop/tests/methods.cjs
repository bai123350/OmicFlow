module.exports = async function methods() {
  const check=(ok,reason)=>{if(!ok) throw Error(reason);};
  const find=selector=>document.querySelector('[data-page="methods"] '+selector);
  const action=name=>find('[data-action="'+name+'"]');
  const input=name=>find('[name="'+name+'"]');
  const fill=(name,value)=>{
    const field=input(name);
    field.value=value;
    field.dispatchEvent(new Event(field.tagName==="SELECT"?"change":"input",{bubbles:true}));
  };
  async function wait(until) {
    for(let i=0;i<100;i++) {
      if(until()&&!document.querySelector('[data-page="methods"]')?.inert)return;
      await new Promise(resolve=>setTimeout(resolve,20));
    }
    throw Error("method timeout "+document.getElementById("lab-content").textContent.slice(-650));
  }
  try {
    await projectDocument();
    const project={name:"Urban",path:"C:\\Sites"};
    const raw=window.__TAURI__.core.invoke;
    const recipe={name:"Park",host:"node",script:"park.py",script_sha256:"c".repeat(64),root:"/study",
      inputs:{demo:"sample.csv",project:"table.csv"},max_seconds:60,parameters:{type:["summer","all"]},
      environment_lock:{sha256:"d".repeat(64),inputs:{demo:"a".repeat(64),project:"b".repeat(64)}}};
    const runs=[];
    let locked,request;
    const checks=[{name:"effect",target:0,unit:"°C",tolerance:0.4}];
    window.__TAURI__.core.invoke=async(name,args)=>{
      if(name==="experiment_recipes") return [recipe];
      if(name!=="method_template")return raw(name,args);
      check(args.projectPath===project.path&&args.sessionId===1,"template scope");
      const r=args.request;
      if(r.action==="list") return locked?[structuredClone(locked)]:[];
      if(r.action==="draft") {
        request=r.input;
        check(request.trial.input==="project"&&request.trial.sha256==="b".repeat(64),"wrong verification file");
        check(request.sample.sha256==="a".repeat(64)&&request.params.type==="all","wrong recipe");
        return {digest:"f".repeat(64),nonce:"nonce",draft:{
          inputs:["sample.csv","params.json"],outputs:["metrics.csv"],trial_input:"table.csv",
          environment:recipe.environment_lock.sha256,repository_revision:request.repository+"/commit/"+request.commit,
          runtime:"Python",dependencies:"3.11",entry:"park.py",sample:checks,trial:checks}};
      }
      check(r.digest==="f".repeat(64),"unbound action");
      if(r.action==="source"){
        check(r.approved&&r.path===recipe.script,"entry consent");
        return {matches:false,sha256:"0".repeat(64)};
      }
      if(r.action==="artifact"){
        check(r.run_id==="example"&&r.csv.name==="x.csv"&&r.csv.text==="x\n8\n10","wrong artifact");
        return {rows:2,mean:9,reported:10,matches:false,sha256:"2".repeat(64)};
      }
      if(r.action==="lock") {
        check(r.nonce==="nonce"&&r.input.paper===request.paper,"unreviewed lock");
        const review=await window.__TAURI__.core.invoke(name,{...args,request:{...r,action:"draft"}});
        const reversed=Object.fromEntries(Object.entries(request.recipe).reverse());
        locked={...review,seq:1,created:100,input:{...request,recipe:reversed},sample:{run_id:"example",status:"unrun"},trial:{run_id:"full",status:"unrun"}};
        return structuredClone(locked);
      }
      if(r.action==="run") {
        check(r.stage==="sample"||locked.sample.status==="passed","premature full experiment");
        runs.push(r.stage);
        const t=locked[r.stage];
        t.status="passed";t.values=[0];t.input_sha256=request[r.stage].sha256;
        t.csv=["x.csv"];
        return {run_id:t.run_id};
      }
      throw Error("unexpected action");
    };
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1,1);
    window.OmicFlowLab.open("methods");
    await wait(()=>input("paper"));
    fill("paper","Park <img id=unsafe> table 3");
    fill("repository","https://github.com/demo/park");
    fill("commit","a".repeat(40));
    fill("dependencies","Python 3.11");
    fill("param-type","all");
    fill("example-csv","effect,sites\n0,10");
    fill("units","°C,count");
    action("from-csv").click();
    check(input("sample-expected").value==="effect = 0 ± 0 °C\nsites = 10 ± 0 count","CSV transcription");
    fill("sample-expected","effect = 0 ± 0.4 °C");
    input("enable-trial").click();
    fill("trial-expected","effect = 0 ± 0.4 °C");
    action("draft").click();
    await wait(()=>action("lock"));
    check(action("lock").disabled&&!locked&&!runs.length&&!document.getElementById("unsafe"),"unreviewed draft");
    fill("sample-expected","effect = 0 ± 0.4 °C");
    check(!action("lock"),"stale draft");
    action("draft").click();
    await wait(()=>input("reviewed"));
    input("reviewed").click();
    action("lock").click();
    await wait(()=>action("run-sample"));
    check(!runs.length&&!action("run-trial"),"sample and trial must be authorized separately");
    action("run-sample").click();
    await wait(()=>action("run-trial"));
    check(runs.join()==="sample","sample execution");
    action("source").click();
    await wait(()=>action("source").parentElement.textContent.includes("入口不符"));
    const upload=action("verify-sample").parentElement;
    const dt=new DataTransfer();
    dt.items.add(new File(["x\n8\n10"],"x.csv"));
    upload.querySelector("input[type=file]").files=dt.files;
    upload.querySelector("input:not([type=file])").value="x";
    action("verify-sample").click();
    await wait(()=>upload.textContent.includes("均值与自报值冲突"));
    Object.assign(locked.sample,{status:"review",archive_version:17,archive_issue:"warning"});
    action("refresh").click();
    await wait(()=>find('[data-stage="sample"][data-state="review"]'));
    const held=find('[data-stage="sample"][data-state="review"]');
    check(!action("run-trial")&&held.textContent.includes("v17")&&held.textContent.includes("实测 0")&&
      held.textContent.includes("撤回"),"withdrawal must block replication without erasing history");
    locked.sample.status="passed";
    action("refresh").click();
    await wait(()=>action("run-trial"));
    action("run-trial").click();
    await wait(()=>find('[data-stage="trial"][data-state="passed"]'));
    check(runs.join()==="sample,trial"&&!action("run-trial"),"finished run");
    check(!document.getElementById("unsafe")&&find(".methods-grid").scrollWidth<=find(".methods-grid").clientWidth+1,"unsafe or overflowing fields");
    action("copy").click();
    await wait(()=>input("paper")?.value.includes("table 3"));
    check(input("trial-expected").value.includes("0.4")&&!action("lock"),"copy must be reviewed again");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch(error) {await fetch("/report",{method:"POST",body:String(error.stack||error)});}
};
