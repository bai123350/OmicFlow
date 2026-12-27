module.exports=async function impact(){
  try{
    await projectDocument();
    const project={name:"Heat",path:"C:\\Heat"};
    const invoke=window.__TAURI__.core.invoke;
    const check=(ok,msg)=>{if(!ok)throw Error(msg);};
    const pin="a".repeat(64),ids=[];
    let revision=2;
    const v={id:1,kind:"analysis",origin:"run",digest:pin,data:{
      recipe:{host:"node",root:"/root",name:"test",script:"script.py",script_sha256:pin},
      receipt:{status:"succeeded",script_sha256:pin,input_sha256:pin,artifacts:[{name:"data.csv",sha256:pin}]}
    }};
    const source={kind:"analysis",locator:"run/data.csv SHA-256 "+pin,label:"data.csv",version:1,digest:pin,url:""};
    window.__TAURI__.core.invoke=async(name,args)=>{
      if(name==="study_archive"&&args.history===true){
        check(!args.action && args.projectPath===project.path&&args.sessionId===1,"not read only");
        return {active:1,versions:args.before?[v]:[{id:2,kind:"notice",data:{},digest:pin}],revision,more:!args.before};
      }
      if(name==="manuscript_workspace"){
        const r=args.request;
        check(r.action==="read","unexpected mutation");
        ids.push(r.revision);
        return {versions:[{revision:2},{revision:1}],current:{revision:r.revision??2,digest:pin,draft:{sections:[
          {heading:"C",citations:[],displays:[{kind:"figure",caption:"plot",source}]}
        ]}},sources:[source]};
      }
      return invoke(name,args);
    };
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1,1);
    window.OmicFlowLab.open("impact");
    const root=document.querySelector('[data-page="impact"]');
    const button=root.querySelector("button");
    for(let i=0;i<50&&button.disabled;i++)await new Promise(r=>setTimeout(r,20));
    const select=root.querySelector('[name="revision"]');
    select.value="1";await select.onchange();
    check(ids.includes(1),"old revision");
    await button.onclick();
    check(root.querySelectorAll('[data-state="indirect"]').length===2,root.textContent);
    revision=3;
    await button.onclick();
    check(!root.querySelector("[data-state]"),"stale preview");
    await fetch("/report",{method:"POST",body:"ok"});
  }catch(error){await fetch("/report",{method:"POST",body:String(error.stack||error)});}
};
