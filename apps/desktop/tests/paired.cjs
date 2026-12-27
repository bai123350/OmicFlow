module.exports = async function paired(){
  const check=(ok,msg)=>{if(!ok)throw Error(msg);};
  try{
    await projectDocument();
    const project={name:"Heat",path:"C:\\Heat"};
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1,1);
    window.KagentFleet.nodes=()=>[{host:"local",local:true},{host:"shared"}];
    const invoke=window.__TAURI__.core.invoke;
    let calls=0;
    window.__TAURI__.core.invoke=async(name,args)=>{
      if(name!=="research_paired_predictions")return invoke(name,args);
      const r=args.request;
      check(args.projectPath===project.path&&args.sessionId===1&&args.taskId==="test-pair","wrong scope");
      check(r.host==="shared"&&r.authorized&&r.independent&&r.labels.join()==="0,1"&&r.ordinals.join()==="3,4","bad request");
      check(r.hashes.join()==="a".repeat(64)+","+"b".repeat(64),"missing pins");
      calls++;
      return calls===1?{n:100,coverage:100,conflicts:0,counts:[80,0,5,15],bounds:[1,10]}:{n:100,coverage:100,conflicts:1};
    };
    const rows=["a","b"].map((host,i)=>({host,ordinal:i+3,predictions_file_sha256:host.repeat(64)}));
    const metric={metric:"accuracy",rows,status:"comparable",split_verification:"verified",
      observation_verification:"verified",prediction_verification:"verified",reasons:[]};
    window.OmicFlowComparison.show({task_id:"test-pair",project:project.path,comparisons:[metric]});
    const box=document.querySelector("#plan-comparison .pair-audit");
    const button=box.querySelector("button");
    const fill=(name,value)=>{
      const node=box.querySelector('[name="'+name+'"]');
      if(node.type==="checkbox")node.checked=value;
      else node.value=value;
      node.dispatchEvent(new Event("input",{bubbles:true}));
    };
    fill("host","shared");fill("rootA","/a");fill("rootB","/b");fill("labels","0\n1");
    check(button.disabled&&!calls,"authorization missing");
    fill("authorized",true);fill("independent",true);
    await button.onclick();
    check(calls===1&&box.textContent.includes("[1, 10]"),box.textContent);
    fill("rootA","/x");
    check(button.disabled&&!box.textContent.includes("[1, 10]"),"stale interval");
    fill("authorized",true);fill("independent",true);
    await button.onclick();
    check(calls===2&&!box.textContent.includes("[1, 10]"),"conflict suppressed");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch(error){await fetch("/report",{method:"POST",body:String(error.stack||error)});}
};
