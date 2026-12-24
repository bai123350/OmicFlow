module.exports=async function quality(){
  const page=()=>document.querySelector('[data-page="quality"]');
  const button=id=>page()?.querySelector('[data-action="'+id+'"]');
  const wait=async fn=>{
    for(let i=0;i<100;i++){
      if(fn())return;
      await new Promise(resolve=>setTimeout(resolve,20));
    }
    throw Error(page()?.textContent||"timeout");
  };
  try{
    await projectDocument();
    const invoke=window.__TAURI__.core.invoke;
    const project={path:"C:\\Sites",name:"Sites"};
    let count=0,study=1;
    window.__TAURI__.core.invoke=async (cmd,args)=>{
      if(cmd!=="research_quality")return invoke(cmd,args);
      if(args.sessionId!==1||args.projectPath!==project.path)throw Error("scope");
      const r=args.request;
      if(r.action==="evaluate"){
        if(r.study!==study||!r.nonce)throw Error("study");
        count++;
      }
      const report={id:3,build:"0.1",created:"today",
        benchmark:{version:"urban",elapsed_ms:2.1,total:1,passed:0,
          cases:[{id:"E08",pass:false,category:"evidence",label:"<img id=bad>",expected:false,actual:true}]},
        protocols:{counts:{repeat:{within:1,failed:1}},unavailable:0},
        matrix:{total:5,counts:{confirmed:3,stale:1,unread:1}},
        screening:{round:1,total:4,decided:3,revised:1,overrides:0,blocked:0},
        manuscript:{revision:2,total:4,located:1,sections:3,missing:[2],manual:2}};
      return {study,history:count&&study===1?[report]:[],more:false};
    };
    window.KagentNavigation.openWorkspace(project);await window.KagentChat.selectSession(1,1);
    window.OmicFlowLab.open("quality");await wait(()=>button("evaluate")&&!button("evaluate").disabled);
    if(count)throw Error("read initiated evaluation");
    button("evaluate").click();await wait(()=>page().querySelector(".quality-case .lab-error"));
    if(count!==1||!["75.0%","25.0%","60.0%"].every(t=>page().textContent.includes(t))||document.getElementById("bad"))throw Error("bad metrics or unsafe text");
    study=2;document.dispatchEvent(new Event("kagent:study-changed"));await wait(()=>!button("evaluate").disabled);
    if(page().textContent.includes("E08"))throw Error("old report");
    await fetch("/report",{method:"POST",body:"ok"});
  }catch(e){await fetch("/report",{method:"POST",body:String(e.stack||e)});}
};
