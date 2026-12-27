module.exports = async function branches(){
  const check=(ok,msg)=>{if(!ok)throw Error(msg);};
  const query=s=>document.querySelector('[data-page="branches"] '+s);
  const action=id=>query('[data-action="'+id+'"]');
  const wait=async fn=>{
    for(let i=0;i<100;i++){
      if(fn())return;
      await new Promise(resolve=>setTimeout(resolve,20));
    }
    throw Error(document.querySelector("#lab-content").textContent);
  };
  try{
    await projectDocument();
    const project={name:"Heat",path:"C:\\Heat"};
    const invoke=window.__TAURI__.core.invoke;
    const b={id:"abc",name:"City",metrics:{score:0,time:80},host:"node",input:"A",params:{window:"1"},
      choices:{window:["1","2","3"]},variants:[{window:"2"},{window:"3"}],seconds:10,max:30};
    const data={study:3,baselines:[b],groups:[]};
    let launches=0;
    const disclosed=[];
    window.__TAURI__.core.invoke=async(name,args)=>{
      if(name==="registered_experiment_runs"&&args.showScores){disclosed.push(...args.shownIds);return [];}
      if(name!=="research_branches")return invoke(name,args);
      check(args.projectPath===project.path&&args.sessionId===1,"unexpected session");
      const {action,plan,approval}=args.request;
      if(action==="read")return data;
      check(plan.study===3&&plan.variants[1].window==="3"&&plan.baseline==="abc","preview");
      if(!approval){
        if(plan.rate)check(plan.rate.groups[0].denominator==="time"&&plan.rate.aggregation==="pooled"&&plan.rate.missing==="reject","incomplete rate");
        return {preview:{plan,approval:"pinned",host:"node",script:"demo.py",sha:"A",input:"input",input_sha:"X",score:0,budget:20}};
      }
      check(plan.limits[0].max===50&&plan.limits[0].metric==="time"&&!plan.rate,"lost locked limit");
      check(approval==="pinned","digest missing");
      launches++;
      data.groups=[{name:b.name,plan,params:b.params,base:0,comparison:{baseline:{score:0,time:80},allowed:[true,true,true]},created:"now",results:[
        {id:"a",params:plan.variants[0],state:"failed",verdict:"failed",error:"<img id=bad>"},
        {id:"b",params:plan.variants[1],state:"succeeded",verdict:"worse",score:-1,delta:-1,metrics:{score:-1,time:40}}]}];
      return data;
    };
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1,1);
    window.OmicFlowLab.open("branches");
    await wait(()=>action("preview"));
    action("preview").click();
    await wait(()=>action("submit"));
    check(launches===0&&query(".lab-stack").textContent.includes("20 s"),"preview was not read-only");
    const input=query('[name="threshold"]');input.value="0.5";input.dispatchEvent(new Event("input",{bubbles:true}));
    check(!action("submit"),"editing must invalidate preview");
    const custom=query('[name="custom-rate"]');
    custom.click();
    query('[name="aggregation"]').value="pooled";
    action("preview").click();await wait(()=>action("submit"));
    check(query(".lab-stack").textContent.includes("score / time"),"missing count labels");
    custom.click();check(!action("submit"),"rate change must invalidate preview");
    query('[name="max-1"]').value="50";
    action("preview").click();await wait(()=>action("submit"));action("submit").click();
    await wait(()=>query(".branch-grid .lab-error"));
    check(disclosed.includes("abc")&&disclosed.includes("b")&&!disclosed.includes("a"),"disclose only measured branches");
    check(launches===1&&!document.getElementById("bad")&&document.getElementById("lab-content").textContent.includes("Δ -1"),"negative or failed results");
    const panel=query(".pareto-panel");
    panel.open=true;
    check(panel.querySelectorAll("[data-tradeoff=frontier]").length===2&&panel.querySelector("[data-tradeoff=unfinished]"),"failed run entered the frontier");
    const limit=panel.querySelectorAll("input[type=number]")[1];
    limit.value="50";limit.dispatchEvent(new Event("input",{bubbles:true}));
    check(launches===1&&panel.querySelectorAll("[data-tradeoff=frontier]").length===1&&
      panel.querySelector("[data-tradeoff=limit]").textContent.includes("abc"),"limit or read-only comparison");
    await fetch("/report",{method:"POST",body:"ok"});
  }catch(e){await fetch("/report",{method:"POST",body:String(e.stack||e)});}
};
