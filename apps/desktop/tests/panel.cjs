module.exports=async function panel(){
  const check=(b,m)=>{if(!b)throw Error(m);};
  const find=sel=>document.querySelector('[data-page="panel"] '+sel);
  const field=name=>find('[name="'+name+'"]');
  const action=name=>find('[data-action="'+name+'"]');
  const fill=(name,value)=>{
    const node=field(name);
    node.value=value;
    node.dispatchEvent(new Event(node.tagName==="SELECT"?"change":"input"));
  };
  const wait=async fn=>{
    for(let i=0;i<135;i++){
      if(fn())return;
      await new Promise(resolve=>setTimeout(resolve,20));
    }
    throw Error("review panel timeout "+document.querySelector("#lab-content").textContent.slice(0,680));
  };
  try{
    await projectDocument();
    const project={name:"Heat",path:"C:\\Heat"};
    const source={key:"v3.1.1",version:3,digest:"a".repeat(64),title:"<img id=unsafe>",text:"Heat decreases.",kind:"abstract"};
    const chapter={...source,key:"m1.1",version:1,kind:"chapter",text:"Night temperature drops."};
    const library={chapters:[chapter],sources:[source,{...source,key:"v3.2.1",text:"sensitive passage"}]};
    let count=0,allow=false,revision=1,failed=false,history=[],inactive=false;
    const confirms=[];
    const invoke=window.__TAURI__.core.invoke;
    window.confirm=text=>{confirms.push(text);return allow;};
    window.__TAURI__.core.invoke=async(cmd,args)=>{
      if(cmd!=="review_panel")return invoke(cmd,args);
      check(args.projectPath===project.path&&args.sessionId===1,"wrong project");
      const r=args.request;
      if(r.action!=="read")check(r.study===4&&r.revision==="r"+revision,"stale scope");
      if(r.action==="run"){
        count++;
        check(r.target.evidence.join(",")===source.key&&r.target.claim===chapter.text,"wrong packet");
        check((r.mode==="model")===r.confirmed,"model consent");
        if(failed)throw Error("changed draft");
        const findings=Array.from({length:4},()=>({source:1,quote:"decreases",stance:"revise",comment:"Check control."}));
        history=[{id:5,created:"2026-12-24",data:{model:r.confirmed?"fixture":null,
          packet:{claim:chapter.text,chapter,evidence:[source]},review:{divided:false,findings}},decisions:[],stale:false}];
        revision++;
      }
      if(r.action==="resolve"){
        check(r.report===5&&r.decision.role===1&&r.decision.outcome==="accept","wrong finding");
        history[0].decisions.unshift([6,"2026-12-24",r.decision]);
        revision++;
      }
      return structuredClone(inactive?{study:null}:{study:4,library,history,model:{provider:"custom",model:"fixture"},revision:"r"+revision});
    };
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1,1);
    window.OmicFlowLab.open("panel");
    await wait(()=>field("chapter"));
    check(action("model").disabled&&!document.getElementById("unsafe"),"requires scope and safe text");
    fill("chapter","m1.1");
    field("evidence").click();
    action("model").click();
    check(!count&&confirms.at(-1).includes("fixture")&&confirms.at(-1).includes(source.text)&&!confirms.at(-1).includes("sensitive"),"must preview only selected evidence");
    allow=true;
    failed=true;
    action("model").click();
    await wait(()=>find('[role="status"]').textContent.includes("changed draft"));
    check(field("claim").value===chapter.text&&field("evidence").checked,"failed run discarded form");
    failed=false;
    action("rules").click();
    await wait(()=>find(".panel-finding mark"));
    check(find(".panel-finding mark").textContent==="decreases"&&!history[0].data.model,"wrong quote");
    fill("role","1");
    fill("outcome","accept");
    fill("note","Review uncertainty bounds.");
    action("resolve").click();
    await wait(()=>find(".lab-stack").textContent.includes("Review uncertainty bounds."));
    check(!document.getElementById("unsafe")&&count===2,"unexpected extra workload");
    fill("note","Keep this draft");
    fill("chapter","m1.1");
    field("evidence").click();
    allow=false;
    action("rules").click();
    check(field("note").value==="Keep this draft"&&count===2,"another action discarded the draft");
    allow=true;
    history[0].stale=true;
    action("reload").click();
    await wait(()=>!action("resolve")&&find(".lab-error"));
    inactive=true;
    action("reload").click();
    await wait(()=>!field("chapter"));
    check(!find(".panel-finding"),"study changed but old panel still visible");
    await fetch("/report",{method:"POST",body:"ok"});
  }catch(e){await fetch("/report",{method:"POST",body:String(e.stack||e)});}
};
