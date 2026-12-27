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
    let count=0,study=1,saved,reviewed=false;
    const source={id:15,target:14,digest:"pinned",decision:"reject",complete:false,
      observed:[{turn:2,tool:"crossref",page:1,facet:1,failed:false}]};
    window.__TAURI__.core.invoke=async (cmd,args)=>{
      if(cmd!=="research_quality")return invoke(cmd,args);
      if(args.sessionId!==1||args.projectPath!==project.path)throw Error("scope");
      const r=args.request;
      if(r.action==="review_overlap"){
        if(r.review.reason!=="different_question"||r.review.binding!=="bound"||r.review.study!==study)throw Error("bad binding");
        reviewed=true;
      }
      if(r.action==="save_case"){
        const c=r.change;
        if(r.study!==1||c.digest!=="pinned"||!c.confirmed||c.source!==15||c.spec.expected[0].turn!==2||c.spec.split!=="holdout"||"observed" in c)throw Error("case");
        saved={source,spec:c.spec,revision:1};
      }
      if(r.action==="evaluate"){
        if(r.study!==study||!r.nonce)throw Error("study");
        count++;
      }
      const report={id:3,build:"0.1",created:"today",
        replay:[{source:15,revision:1,hash:"pinned",label:saved?.spec.label,pass:null,expected:1,actual:1,errors:[]}],
        benchmark:{version:"urban",elapsed_ms:2.1,total:1,passed:0,
          cases:[{id:"E08",pass:false,category:"evidence",label:"<img id=bad>",expected:false,actual:true}]},
        protocols:{counts:{repeat:{within:1,failed:1}},unavailable:0},
        matrix:{total:5,counts:{confirmed:3,stale:1,unread:1}},
        screening:{round:1,total:4,decided:3,revised:1,overrides:0,blocked:0},
        manuscript:{revision:2,total:4,located:1,sections:3,missing:[2],manual:2}};
      return {study,history:count&&study===1?[report]:[],more:false,sources:study===1?[source]:[],cases:study===1&&saved?[saved]:[],
        overlap:study===1&&saved?{pinned:{state:"review",source:15,revision:0,binding:"bound",eligible:reviewed,reason:reviewed?"different_question":"",matches:[{kind:"paper",source:10,revision:1}]}}:{}};
    };
    window.KagentNavigation.openWorkspace(project);await window.KagentChat.selectSession(1,1);
    window.OmicFlowLab.open("quality");await wait(()=>button("evaluate")&&!button("evaluate").disabled);
    if(count)throw Error("read initiated evaluation");
    page().querySelector("details").open=true;
    if(!button("save-case").disabled)throw Error("missing approval");
    page().querySelector("input[name=label]").value="retry case";
    page().querySelector("input[type=checkbox]").click();
    button("save-case").click();await wait(()=>page().textContent.includes("v1 retry case"));
    const reason=page().querySelector("[name=overlap-reason]");
    reason.value="different_question";reason.onchange();
    button("review-overlap").click();
    await wait(()=>reviewed&&page().textContent.includes("计入复核分"));
    button("evaluate").click();await wait(()=>page().querySelector(".quality-case .lab-error"));
    if(!/无法判断|unknown/.test(page().textContent))throw Error("trace status");
    if(count!==1||!["75.0%","25.0%","60.0%"].every(t=>page().textContent.includes(t))||document.getElementById("bad"))throw Error("bad metrics or unsafe text");
    study=2;document.dispatchEvent(new Event("kagent:study-changed"));await wait(()=>!button("evaluate").disabled);
    if(page().textContent.includes("E08")||button("save-case"))throw Error("old report or cases");
    await fetch("/report",{method:"POST",body:"ok"});
  }catch(e){await fetch("/report",{method:"POST",body:String(e.stack||e)});}
};
