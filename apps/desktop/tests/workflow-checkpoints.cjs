module.exports=async function checkpoints(){
  const check=(ok,msg)=>{if(!ok)throw Error(msg);};
  const button=n=>document.querySelector('[data-page="workflow-checkpoints"] [data-action="'+n+'"]');
  async function wait(fn){
    for(let i=0;i<120;i++){if(fn())return;await new Promise(resolve=>setTimeout(resolve,20));}
    throw Error(document.querySelector("#lab-content").textContent);
  }
  try{
    await projectDocument();
    const project={name:"Heat",path:"C:\\Heat"},invoke=window.__TAURI__.core.invoke;
    let approved=0,dispatches=0;
    window.__TAURI__.core.invoke=async(name,args)=>{
      if(name==="chat_send")dispatches++;
      if(name!=="workflow_checkpoints")return invoke(name,args);
      check(args.projectPath===project.path&&args.sessionId===1,"scope");
      const q=args.request;
      if(q.action==="approve"){
        check(q.id==="a"&&q.digest==="r1"&&q.step==="D","approval binding");approved++;
      }
      return {review:true,items:[{template:"test",model:"fixture",id:"a",digest:approved?"r2":"r1",resume:"resume:test:a:r2",material:"研究材料",steps:{
        B:{status:"done",answer:"<img src=x>"},D:{status:approved?"approved":"waiting"}
      }}]};
    };
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1,1);
    window.OmicFlowLab.open("workflow-checkpoints");
    await wait(()=>button("approve"));
    check(!button("restore")&&!document.querySelector("#lab-content img"),"unreviewed resume or raw markup");
    const approve=button("approve");approve.click();approve.click();
    await wait(()=>button("restore"));
    check(approved===1,"approval replay");
    button("restore").click();
    check(document.querySelector("#chat-question").value==="研究材料"&&!dispatches,"must only prepare a draft");
    await fetch("/report",{method:"POST",body:"ok"});
  }catch(e){await fetch("/report",{method:"POST",body:String(e.stack||e)});}
};
