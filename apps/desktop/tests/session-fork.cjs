module.exports=async function sessionFork(){
  const check=(ok,msg)=>{if(!ok)throw Error(msg);};
  const el=s=>document.querySelector('[data-page="session-fork"] '+s);
  async function wait(fn){
    for(let i=0;i<120;i++){if(fn())return;await new Promise(resolve=>setTimeout(resolve,20));}
    throw Error(document.querySelector("#lab-content").textContent);
  }
  try{
    await projectDocument();
    const project={name:"Heat",path:"C:\\Heat"},invoke=window.__TAURI__.core.invoke;
    let created=0,sent=0,selected=null;
    window.__TAURI__.core.invoke=async(name,args)=>{
      if(name==="chat_send")sent++;
      if(name!=="fork_session")return invoke(name,args);
      check(args.projectPath===project.path&&args.sessionId===1,"scope");
      const q=args.request;
      if(q.action==="list")return {points:[{ordinal:2},{ordinal:1,description:"假设"}],effects:"外部结果仍然存在"};
      check(!q.reference&&!q.findings,"unexpected material sharing");
      if(q.action==="preview")return {summary:"第"+q.ordinal+"轮 <img src=x>",digest:"r"+q.ordinal};
      check(q.action==="create"&&q.ordinal===1&&q.digest==="r1"&&q.creation,"preview binding");
      created++;return {id:7};
    };
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1,1);
    window.KagentChat.selectSession=async(id,expected)=>{selected=[id,expected];};
    window.OmicFlowLab.open("session-fork");
    await wait(()=>el("pre")?.textContent.includes("第2轮"));
    const choice=el("select");choice.value="1";choice.dispatchEvent(new Event("change"));
    await wait(()=>el("pre")?.textContent.includes("第1轮"));
    check(!el("img")&&!created,"untrusted preview or automatic fork");
    const create=el('[data-action="create"]');create.click();create.click();
    await wait(()=>selected);
    check(created===1&&selected.join()==="7,1"&&!sent,"unexpected dispatch or duplicate creation");
    await fetch("/report",{method:"POST",body:"ok"});
  }catch(e){await fetch("/report",{method:"POST",body:String(e.stack||e)});}
};
