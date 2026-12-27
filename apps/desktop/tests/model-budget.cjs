module.exports=async function budget(){
  const check=(ok,msg)=>{if(!ok)throw Error(msg);};
  const el=s=>document.querySelector('[data-page="model-budget"] '+s);
  const button=n=>el('[data-action="'+n+'"]');
  async function wait(fn){
    for(let i=0;i<120;i++){if(fn())return;await new Promise(resolve=>setTimeout(resolve,20));}
    throw Error(document.querySelector("#lab-content").textContent);
  }
  try{
    await projectDocument();
    const project={name:"Heat",path:"C:\\Heat"},invoke=window.__TAURI__.core.invoke;
    let limit=null,holds=[{id:"batch",remaining:2}];
    window.__TAURI__.core.invoke=async(name,args)=>{
      if(name!=="project_model_budget")return invoke(name,args);
      check(args.projectPath===project.path,"scope");
      const q=args.request;
      if(q.action==="set"){check(q.limit===10,"limit");limit=q.limit;}
      if(q.action==="release"){check(q.reservation==="batch","release");holds=[];}
      return {day:"2026-01-01",limit,holds,reserved:holds.length?2:0,sent:3,estimated:44,dispatched:1,settled:1,unconfirmed:1,input:21,output:null,input_reports:1,output_reports:0};
    };
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1,1);
    window.OmicFlowLab.open("model-budget");
    await wait(()=>button("set"));
    check(!button("disable")&&el("table").textContent.includes("44"),"disabled default");
    el("input").value=10;button("set").click();
    await wait(()=>el("strong").textContent.includes("5 / 10"));
    window.confirm=()=>true;button("release").click();
    await wait(()=>el("strong").textContent.includes("7 / 10"));
    check(!button("release"),"stale reservation");
    await fetch("/report",{method:"POST",body:"ok"});
  }catch(e){await fetch("/report",{method:"POST",body:String(e.stack||e)});}
};
