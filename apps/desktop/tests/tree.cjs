module.exports=async function tree(){
  const q=selector=>document.querySelector('[data-page="tree"] '+selector);
  const button=id=>q('[data-action="'+id+'"]');
  async function wait(fn){
    for(let i=0;i<120;i++){if(fn())return;await new Promise(r=>setTimeout(r,20));}
    throw Error(document.querySelector("#lab-content").textContent);
  }
  try{
    await projectDocument();
    const p={path:"C:\\Sites",name:"Sites"};
    const invoke=window.__TAURI__.core.invoke;
    let state=null,calls=0;
    const disclosures=[];
    const plan={id:"pair",baseline:"first",metric:"score",threshold:1,seconds:20};
    window.__TAURI__.core.invoke=async(cmd,args)=>{
      if(cmd==="registered_experiment_runs"&&args.showScores){disclosures.push(args.shownIds.join());return [];}
      if(cmd==="research_branches")return {study:5,groups:[{plan,name:"test",created:"now"}]};
      if(cmd!=="experiment_tree")return invoke(cmd,args);
      const r=args.request;
      if(r.id!=="pair"||r.study!==5||args.projectPath!==p.path)throw Error("scope");
      if(r.action!=="read"){
        if(r.revision!=="r"+calls)throw Error("stale");
        calls++;
        if(r.action==="enable"&&r.limit!==2)throw Error("budget");
        state=r.action==="pause"?"paused":"waiting";
      }
      return {plan,params:{a:0},score:0,options:{a:[1,2,3]},host:"node",script:"demo.py",revision:"r"+calls,
        results:[{id:"a",verdict:"better",score:2,delta:2,params:{a:1}},{id:"b",verdict:"failed",params:{a:2}},
          ...(state?[{id:"c",verdict:"queued",params:{a:3}}]:[])],tree:state&&{state,limit:2,nodes:[{parent:"a"}]}};
    };
    window.KagentNavigation.openWorkspace(p);await window.KagentChat.selectSession(1,1);
    window.OmicFlowLab.open("tree");await wait(()=>button("enable"));
    window.confirm=()=>false;button("enable").click();if(calls)throw Error("unauthorized");
    window.confirm=()=>true;button("enable").click();await wait(()=>button("pause"));
    if(!q(".tree-rows").textContent.includes("A → #1"))throw Error("missing parent");
    button("pause").click();await wait(()=>button("resume"));
    button("resume").click();await wait(()=>button("pause"));
    if(calls!==3)throw Error("unexpected transitions");
    if(!disclosures.length || disclosures.some(ids=>ids!=="first,a"))throw Error("reported scores for hidden tree nodes");
    await fetch("/report",{method:"POST",body:"ok"});
  }catch(e){await fetch("/report",{method:"POST",body:String(e.stack||e)});}
};
