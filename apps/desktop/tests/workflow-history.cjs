module.exports=async function historyDraft(){
  const check=(v,m)=>{if(!v)throw Error(m);};
  const get=id=>document.getElementById("wf-"+id);
  const q=selector=>get("history").querySelector(selector);
  const wait=async fn=>{
    for(let i=0;i<120;i++){if(fn())return;await new Promise(resolve=>setTimeout(resolve,20));}
    throw Error(get("history").textContent+" "+get("status").textContent);
  };
  try{
    await projectDocument();
    const project={name:"Study",path:"C:\\Research"};
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1,1);
    const invoke=window.__TAURI__.core.invoke;
    let saved=null, revision=4;
    const versions=["discovery","analysis","analysis","briefing","analysis","analysis"].map((kind,i)=>({
      kind,id:i+1,session:i===5?2:1,digest:"d"+i,created:"today",data:{
        summary:"ssh private-host",recipe:{name:"/srv/frozen/recipe.py"},approval:"grant",receipt:{status:i===4?"failed":"succeeded"},
        evidence:i===1||i===2?[{version:1,digest:"d0"}]:[]
      }
    }));
    window.__TAURI__.core.invoke=async(name,args)=>{
      if(name==="list_workflow_templates"||name==="list_specialists")return [];
      if(name==="study_archive"){
        check(args.projectPath===project.path&&args.sessionId===1,"incorrect scope");
        return {active:5,revision,versions,more:false};
      }
      if(name==="save_workflow_template"){saved=structuredClone(args.template);return saved;}
      return invoke(name,args);
    };
    window.KagentSettings.open("workflows");
    get("history").open=true;
    q('[data-action="reload"]').click();
    await wait(()=>q("[data-version]"));
    check(!q('[data-version="5"]')&&!q('[data-version="6"]'),"failed or foreign record");
    for(const n of [4,1,3,2])q('[data-version="'+n+'"]').click();
    const draft=q('[data-action="draft"]');
    draft.click();await wait(()=>q('[role="status"]').textContent.includes("补全"));
    const step=(n,el)=>q('[data-node="'+n+'"] '+el);
    for(const n of [1,2,3,4]){
      for(const field of ["input","method"]){
        const el=step(n,'[name="'+field+'"]');el.value=field+n;el.dispatchEvent(new Event("input"));
      }
      if(n===4)for(const dep of [2,3])step(4,'[data-dep="'+dep+'"]').click();
      step(n,'[name="confirmed"]').click();
    }
    check(step(2,'[data-dep="1"]').checked&&step(3,'[data-dep="1"]').checked,"verified edges");
    const cyclic=step(1,'[data-dep="4"]');
    cyclic.click();step(1,'[name="confirmed"]').click();draft.click();
    await wait(()=>q('[role="status"]').textContent.includes("循环"));
    cyclic.click();step(1,'[name="confirmed"]').click();draft.click();
    await wait(()=>!get("history").open);
    check(!saved&&get("use").disabled&&!get("save").disabled,"automatic save or use");
    get("save").click();await wait(()=>saved);
    const [a,b,c,d]=saved.steps;
    check(saved.steps.length===4&&!a.depends_on.length&&b.depends_on.join()===a.id&&c.depends_on.join()===a.id&&
      d.depends_on.join()===[b.id,c.id].join(),"graph shape");
    check(!/private-host|srv|grant|Research|recipe\.py/.test(JSON.stringify(saved))&&d.instructions.includes("method4"),"template contains machine data");
    revision++;
    get("history").open=true;q('[data-action="reload"]').click();await wait(()=>q("[data-version]"));
    q('[data-version="1"]').click();
    for(const field of ["input","method"]){
      const el=step(1,'[name="'+field+'"]');el.value="generic";el.dispatchEvent(new Event("input"));
    }
    step(1,'[name="confirmed"]').click();revision++;draft.click();
    await wait(()=>q('[role="status"]').textContent.includes("变化"));
    await fetch("/report",{method:"POST",body:"ok"});
  }catch(e){await fetch("/report",{method:"POST",body:String(e.stack||e)});}
};
