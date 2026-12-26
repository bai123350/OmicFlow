module.exports = async function graph(){
  const check=(ok,why)=>{if(!ok) throw Error(why);};
  const find=s=>document.querySelector('[data-page="graph"] '+s);
  const action=id=>find('[data-action="'+id+'"]');
  const field=name=>find('[name="'+name+'"]');
  const node=id=>find('.graph-results [data-id="'+id+'"]');
  const center=()=>find(".graph-center");
  const search=value=>{
    field("search").value=value;
    field("search").dispatchEvent(new Event("input"));
  };
  const wait=async cb=>{
    for(let i=0;i<110;i++) {
      if(cb()) return;
      await new Promise(r=>setTimeout(r,20));
    }
    throw Error("Graph timeout "+document.querySelector("#lab-content").textContent.slice(0,800));
  };
  const invoke=window.__TAURI__.core.invoke;
  const project={name:"Park",path:"C:\\Park"};
  const item=(kind,title,detail,version,warning="")=>({
    kind,title,detail,version,warning,digest:"f".repeat(64),created:"2026-12-01",locator:"sources[3]"
  });
  const records={
    a:item("paper","Shade over parks <img id=hack>","DOI 10.1234/shade",3),
    b:item("claim","Less heat","°C",3),
    c:item("dataset","Station readings","eligible",1),
    d:item("experiment","Earlier analysis","failed",2,"Needs review")
  };
  const links=[{from:"a",to:"b",kind:"supports",detail:"Darker places were cooler."}];
  let rev=7, study=2, hold, release, count=0, releaseAnswer;
  window.__TAURI__.core.invoke=async(cmd,args)=>{
    if(cmd!=="research_graph")return invoke(cmd,args);
    check(args.projectPath===project.path && args.sessionId===1,"scope");
    const r=args.request;
    if(r.action==="scope") {
      check(r.study===2&&r.round===4,"wrong screening scope");
      return {study,rounds:[4],round:4,title:"Graph "+study,revision:"included-v1",included:1,readable:1,blocked:1,
        nodes:{paper:records.a,passage:item("passage","Checked source","Shade in parks.",3)},
        edges:[{from:"paper",to:"passage",kind:"contains",detail:""}],hidden:0,unresolved:0,outside:[]};
    }
    if(r.action==="ask"||r.action==="evaluate") {
      check(r.study===2&&r.round===4&&r.revision==="included-v1","unbound question");
      const result={study,round:4,revision:r.revision,total:1,answers:[
        {paper:"paper",source:"passage",quote:"Shade <img id=quote-hack> in parks.",version:3,locator:"sources[3]",page:7,digest:"f".repeat(64)}]};
      if(r.question==="slow")return new Promise(ok=>{releaseAnswer=()=>ok(result);});
      if(r.question==="changed")return {...result,revision:"included-v2"};
      if(r.action==="evaluate") {
        check(r.expected.length===1&&r.expected[0].role==="counter"&&r.expected[0].paper==="paper","wrong labels");
        const overall={count:1,found:[0,0,0],original:[0,0,0]};
        result.labels={current:[{id:1,question:r.question,expected:r.expected}],stale:1};
        result.recall={first:7,overall,counter:overall,condition:{count:0},support:{count:0},
          papers:[{...r.expected[0],rank:7,title:"A <img id=bad>"}]};
      }
      return result;
    }
    if(r.action!=="read") {
      check(r.study===study&&r.revision==="r"+rev,"wrong revision");
      check(r.from==="a"&&r.to==="c","wrong link");
      if(r.action==="link"){
        check(r.note==="Same sites?","wrong note");
        links.push({from:r.from,to:r.to,kind:"manual",detail:r.note});
      }else if(r.action==="unlink")links.pop();
      else throw Error("unexpected action");
      rev++;
    }
    count++;
    const result=structuredClone({
      study,revision:"r"+rev,title:"Graph "+study,rounds:[4],
      nodes:study===2?records:{z:item("method","New study","x",9)},
      edges:study===2?(r.before===4?[...links,{from:"a",to:"c",kind:"manual",detail:"Earlier note"}]:links):[],
      before:r.before??null,hidden:0,unresolved:0,outside:study===2&&rev===9&&!r.before?[[3,1]]:[]
    });
    if(hold)return new Promise(ok=>{release=()=>ok(result);});
    return result;
  };
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1,1);
    window.OmicFlowLab.open("graph");
    await wait(()=>node("a"));
    check(!document.getElementById("hack"),"markup injected");
    check(center().textContent.includes("sources[3]") && center().textContent.includes("f".repeat(64)),"locator missing");
    action("neighbor").click();
    check(center().dataset.id==="b"&&find(".graph-branch").textContent.includes("cooler"),"follow quote");
    action("back").click();
    check(center().dataset.id==="a","back");
    field("warnings").click();
    check(node("d")&&!node("a")&&action("pin").disabled,"warnings");
    field("warnings").click();
    search("10.1234/shade");
    check(center().dataset.id==="a"&&!node("b"),"DOI search");
    action("pin").click();
    search("station");
    field("reason").value="Same sites?";
    action("link").click();
    await wait(()=>action("unlink"));
    check(find(".graph-branch").textContent.includes("Same sites?"),"missing annotation");
    window.confirm=()=>true;
    action("unlink").click();
    await wait(()=>rev===9&&!action("unlink"));
    check(count===3,"navigation should be local");
    action("locate").click();
    await wait(()=>action("latest")&&action("unlink"));
    check(center().dataset.id==="a"&&find(".graph-focus").textContent.includes("Earlier note"),"manual link displaced by archive pagination");
    const setScope=value=>{
      field("scope").value=value;
      field("scope").dispatchEvent(new Event("change"));
    };
    setScope("4");
    await wait(()=>node("paper")&&action("ask"));
    check(!node("c")&&!action("pin")&&!action("neighbor").textContent.includes("analysis"),"scope exposes unrelated nodes");
    const ask=value=>{
      field("question").value=value;
      field("question").dispatchEvent(new Event("input"));
      action("ask").click();
    };
    ask("Shade");
    await wait(()=>action("source"));
    check(!document.getElementById("quote-hack")&&find(".graph-answers").textContent.includes("p. 7")&&rootFits(),"safe scoped citation");
    action("source").click();
    check(center().dataset.id==="passage","locate checked source");
    find(".graph-recall").open=true;
    field("role").value="counter";
    action("label").click();
    action("evaluate").click();
    await wait(()=>action("missed"));
    check(!document.getElementById("bad")&&find('[data-metric="counter"]').textContent.includes("@6 0/1")&&rootFits(),"counter recall");
    action("missed").click();
    check(center().dataset.id==="paper","missing reference jump");
    field("judgments").value="1";field("judgments").dispatchEvent(new Event("change"));
    check(field("question").value==="Shade"&&action("remove-label"),"reopen labels");
    ask("changed");
    await wait(()=>find(".graph-answers .lab-error"));
    check(!action("source"),"old scope answered after revision changed");
    ask("slow");
    await wait(()=>releaseAnswer);
    setScope("");
    await wait(()=>node("a"));
    releaseAnswer();
    await new Promise(ok=>setTimeout(ok,40));
    check(!field("question")&&!action("source"),"answer appeared outside its round");
    hold=true;
    action("refresh").click();
    await wait(()=>release);
    hold=false; study=3;
    document.dispatchEvent(new Event("kagent:study-changed"));
    await wait(()=>node("z"));
    release();
    await new Promise(ok=>setTimeout(ok,80));
    check(!node("a")&&center().dataset.id==="z","late reply crossed study");
    check(rootFits(),"graph overflows");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch(error) {
    await fetch("/report",{method:"POST",body:String(error.stack||error)});
  }
  function rootFits() {
    const panel=document.querySelector("#lab-content");
    return panel.scrollWidth<=panel.clientWidth+1;
  }
};
