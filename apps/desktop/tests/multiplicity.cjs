module.exports=async function multiplicity(){
  try{
    await projectDocument();
    const project={name:"Heat",path:"C:\\Heat"};
    const invoke=window.__TAURI__.core.invoke;
    const view={study:7,families:[]};
    const check=(ok,msg)=>{if(!ok)throw Error(msg);};
    window.__TAURI__.core.invoke=async(name,args)=>{
      if(name!=="research_multiplicity")return invoke(name,args);
      const {action,study,family,digest,evidence,confirmed}=args.request;
      check(args.sessionId===1&&args.projectPath===project.path,"scope");
      if(action==="read")return view;
      check(study===7,"study");
      if(action==="lock"){
        check(family.tests.length===3&&family.procedure==="bh"&&family.alpha===0.05,"lock");
        view.families.push({plan:family,locked:"2026-01-01",digest:"pin"});
      }else{
        check(digest==="pin"&&evidence.length===3,"wrong pin or partial family");
        if(!evidence[2].p)return {missing:["t3"],total:3};
        check(confirmed,"unconfirmed");
        view.families[0].result={rows:evidence.map((item,i)=>({...item,adjusted:[0.03,0.06,0.9][i],meets:i===0}))};
      }
      return view;
    };
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1,1);
    window.OmicFlowLab.open("multiplicity");
    const root=document.querySelector('[data-page="multiplicity"]');
    const action=key=>root.querySelector('[data-action="'+key+'"]');
    for(let i=0;i<50&&!action("add");i++)await new Promise(r=>setTimeout(r,20));
    action("add").click();
    for(const input of root.querySelectorAll('input[type="text"]'))input.value="study";
    root.querySelectorAll('[name="id"]').forEach((input,i)=>input.value="t"+(i+1));
    await action("lock").onclick();
    root.querySelectorAll('[name="p"]').forEach((input,i)=>input.value=["0.01","0.04",""][i]);
    root.querySelectorAll('[name="source"]').forEach(input=>input.value="Table A");
    await action("evaluate").onclick();
    check(root.querySelector(".lab-error").textContent.includes("t3"),root.textContent);
    root.querySelectorAll('[name="p"]')[2].value="0.90";
    root.querySelector('[name="confirmed"]').checked=true;
    await action("evaluate").onclick();
    check(!action("evaluate")&&root.textContent.includes("0.03")&&root.textContent.includes("0.06"),root.textContent);
    await fetch("/report",{method:"POST",body:"ok"});
  }catch(error){await fetch("/report",{method:"POST",body:String(error.stack||error)});}
};
