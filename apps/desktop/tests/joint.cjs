module.exports = async function joint() {
  const check=(value,why)=>{if(!value) throw Error(why);};
  const wait=async (predicate,why)=>{
    for(let i=0;i<130;i++){
      if(predicate())return;
      await new Promise(resolve=>setTimeout(resolve,20));
    }
    throw Error(why+" · "+document.querySelector("#chat-log").textContent.slice(-450));
  };
  try{
    await projectDocument();
    const project={name:"River",path:"C:\\River"};
    const a="ea5eb943-5c0d-4da9-9cf3-35a122c57ae6", b="71d3b4ba-7f8b-417f-a3fa-639e655077d5";
    const invoke=window.__TAURI__.core.invoke;
    const opened=[];
    let state="queued",hold=false,release;
    const first="https://doi.org/10.1234/river";
    const fixture=id=>({request:id,study:1,state:id===a?"completed":state,summary:id===a?"First search":state,
      version:id===a?12:state==="partial"?19:null,
      papers:id===a?[{id:1,primary:true,title:"Alpha",urls:[first]}]:
        state==="partial"?[{id:1,primary:true,title:"Beta <img id=bad>",urls:["https://doi.org/10.1234/beta"]},
          {id:2,counter:true,title:"Negative",urls:[],blocked:true}]:[],
      datasets:id===b&&state==="partial"?[{id:1,title:"Local",urls:[]}]:[]});
    window.__TAURI__.core.invoke=async (cmd,args)=>{
      if(cmd==="open_literature_doi"){opened.push(args);return;}
      if(cmd!=="joint_search_receipts") return invoke(cmd,args);
      check(args.projectPath===project.path && args.sessionId===1,"scope");
      const values=args.requests.map(fixture).reverse();
      if(hold)return new Promise(resolve=>{release=()=>resolve(values);});
      return values;
    };
    window.KagentNavigation.openWorkspace(project);
    for(const id of [a,b])window.turns.push({request_id:id,user:"联合检索 "+(id===a?"A":"B"),answer:"已登记",mode:"study_discovery",action:"research",source_urls:[],evidence:[]});
    window.turns.push({request_id:"49210402-c9fb-4d75-b26a-dc9bd1383c78",user:"上批链接",answer:"[1] Beta\nDOI：https://doi.org/10.1234/beta",
      joint_origin:b,mode:"replay",action:"research",source_urls:["https://doi.org/10.1234/beta"],evidence:[]});
    await window.KagentChat.selectSession(1,1);
    const card=id=>document.querySelector('[data-joint="'+id+'"]');
    await wait(()=>card(a)?.textContent.includes("Alpha")&&card(b)?.dataset.state==="queued","two requests, each bound to its own row");
    check(!card(b).textContent.includes("Alpha"),"pending search leaked an older title");
    card(a).querySelector(".doi-source").click();
    await wait(()=>opened.length,"click a checked link");
    check(opened[0].doi==="10.1234/river","wrong link target");
    state="partial";
    await wait(()=>card(b)?.dataset.state==="partial","polling did not replace the queued receipt");
    const text=card(b).textContent;
    check(text.includes("Negative") && text.includes("Local") && text.includes("Beta") && text.includes("v19") && !document.getElementById("bad"),"unsafe or incomplete result groups");
    check(card(b).querySelectorAll(".doi-source").length===1,"blocked candidates have no clickable links");
    const replay=document.querySelector('[data-joint-replay="'+b+'"]');
    check(replay?.dataset.jointValid==="true","verified link replay is missing");
    if(window.OmicFlowLab.has("screening")){
      const open=window.OmicFlowLab.open;
      let chosen;
      window.OmicFlowLab.open=(id,params)=>{chosen=[id,params.version];};
      card(b).querySelector(".joint-screen").click();
      check(chosen?.[0]==="screening" && chosen[1]===19,"wrong screening snapshot");
      window.OmicFlowLab.open=open;
    }
    hold=true;
    document.dispatchEvent(new Event("kagent:study-changed"));
    await wait(()=>release,"pending lookup");
    hold=false;
    state="unavailable";
    document.dispatchEvent(new Event("kagent:study-changed"));
    await wait(()=>card(b)?.dataset.state==="unavailable","study change not observed");
    release();
    await new Promise(resolve=>setTimeout(resolve,80));
    check(!card(b).textContent.includes("Beta")&&!card(b).querySelector(".joint-screen"),"late response crossed a study change");
    check(replay.dataset.jointValid==="false" && !replay.querySelector(".copy-source-links")?.getClientRects().length,
      "old replay links remained clickable");
    await window.KagentChat.selectSession(null,1);
    check(!card(a)&&!card(b),"old session cards remain");
    await fetch("/report",{method:"POST",body:"ok"});
  }catch(error){await fetch("/report",{method:"POST",body:String(error.stack||error)});}
};
