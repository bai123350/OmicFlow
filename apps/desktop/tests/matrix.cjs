module.exports = async function matrix() {
  const check=(ok,msg)=>{ if(!ok) throw Error(msg); };
  const find=selector=>document.querySelector('[data-page="matrix"] '+selector);
  const action=name=>find('[data-action="'+name+'"]');
  const field=name=>find('[name="'+name+'"]');
  const fill=(name,value)=>{
    const input=field(name);
    input.value=value;
    input.dispatchEvent(new Event(input.tagName==="SELECT"?"change":"input",{bubbles:true}));
  };
  async function wait(test) {
    for(let i=0;i<120;i++) {
      if(test()) return;
      await new Promise(resolve=>setTimeout(resolve,20));
    }
    throw Error("Matrix timeout "+document.querySelector("#lab-content").textContent.slice(0,750));
  }
  const original=window.__TAURI__.core.invoke;
  const project={name:"Sites",path:"C:\\Sites"};
  const quote="Night cooling was 0 °C.";
  const source={database:"Read",version:12,digest:"a".repeat(64),locator:"p:3",level:"full_text",page:3,
    text:quote+" Daytime cooling was 1.5 °C. <img id=unsafe>\nCooling: 5 °C"};
  const papers=[
    {id:"A",key:"study001",title:"Urban cooling",urls:["https://doi.org/10.1024/example"],blocked:false,sources:[source]},
    {id:"B",key:"study002",title:"Title only",urls:[],blocked:false,sources:[{...source,text:"",level:"bibliography",page:null}]}
  ];
  const rows=papers.map(p=>({paper:p.id,condition:"",cells:{}})), fields=[], history=[];
  let revision=0, exported, stale=false, fail=false;
  window.__TAURI__.core.invoke=async(name,args)=>{
    if(name!=="evidence_matrix") return original(name,args);
    const r=args.request;
    check(args.projectPath===project.path&&args.sessionId===1,"wrong scope");
    check(r.study===5&&r.round===2,"wrong batch");
    if(r.action!=="read") check(r.revision==="m"+revision,"revision stale");
    const result={study:5,round:2,rounds:[2,1],papers,rows,fields};
    if(r.action==="fields") fields.push(...r.fields);
    else if(r.action==="convert"){
      check(r.actor==="Alice"&&r.target==="cm","preview options incorrect");
      return {preview:{batch:{field:"Cooling",rule:"v1",actor:"Alice",count:0},rows:[{paper:"A",status:"unread"}]}};
    }
    else if(r.action==="row") rows.push({paper:r.paper,condition:r.condition,cells:{}});
    else if(r.action==="cell") {
      if(fail) throw Error("revision conflict");
      check(r.value.version===12&&r.value.locator==="p:3"&&r.paper==="A"&&r.condition==="","wrong source");
      const cell={...r.value,digest:source.digest,page:3,revision:revision+1,created:"2026-02-01",stale:false};
      rows[0].cells[r.field]=cell;
      history.unshift(cell);
    } else if(r.action==="history") {
      const target=r.paper==="A"&&r.condition===""&&r.field==="Cooling";
      result.history=target?history:[];
      result.suggestions=target?[{raw:"5",unit:"°C",quote:"Cooling: 5 °C",version:12,locator:"p:3"}]:[];
    }
    else if(r.action==="export") {
      exported=r;
      result.csv_path="reports/summary.csv";
      result.bib_path="reports/summary.bib";
    } else if(r.action!=="read") throw Error("Unexpected action "+r.action);
    if(["fields","row","cell"].includes(r.action)) revision++;
    result.revision="m"+revision;
    if(stale) rows[0].cells.Cooling.stale=true;
    return structuredClone(result);
  };
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1,1);
    window.OmicFlowLab.open("matrix",{study:5,round:2});
    await wait(()=>field("fields"));
    fill("fields","Cooling\nDuration");
    action("fields").click();
    const cell=(id,field="Cooling")=>find('[data-paper="'+id+'"][data-condition=""] [data-field="'+field+'"]');
    await wait(()=>cell("B"));
    check(fields.join(",")==="Cooling,Duration"&&cell("A").dataset.state==="unread","unread fields misrepresented");
    fill("operator","Alice");
    action("preview-conversion").click();
    await wait(()=>field("operator").closest("details").textContent.includes("v1 · Alice"));
    check(!action("confirm-conversion"),"empty conversion must never submit");
    cell("B").click();
    await wait(()=>field("state")?.value==="unread");
    check(field("state").disabled||field("state").querySelector('[value="reported"]').disabled,"metadata cannot back measurements");
    cell("A").click();
    await wait(()=>find(".matrix-text")?.textContent.startsWith(quote));
    check(!document.getElementById("unsafe"),"unsafe context HTML");
    check(action("use-candidate")&&!field("raw").value&&!field("confirmed").checked,"candidate must be optional");
    action("use-candidate").click();
    check(field("raw").value==="5"&&field("unit").value==="°C"&&field("quote").value==="Cooling: 5 °C"&&
      !field("normalized").value&&!field("confirmed").checked&&action("use-candidate").disabled&&!history.length,
      "candidate must stay an unconfirmed draft and must not replace later edits");
    fill("state","reported");
    const range=document.createRange(), body=find(".matrix-text").firstChild;
    range.setStart(body,0); range.setEnd(body,quote.length);
    const selection=window.getSelection();
    selection.removeAllRanges(); selection.addRange(range);
    action("use-quote").click();
    check(field("quote").value===quote,"source selection not captured");
    fill("raw","0"); fill("normalized","0"); fill("unit","°C");
    field("confirmed").click();
    fail=true;
    action("save").click();
    await wait(()=>find('[role="status"]').textContent.includes("revision conflict"));
    check(field("raw").value==="0"&&field("confirmed").checked,"revision conflict discarded the form");
    fail=false;
    action("save").click();
    await wait(()=>cell("A")?.dataset.state==="reported");
    check(history[0].confirmed&&cell("A").textContent.includes("0"),"lost confirmed zero");
    cell("A").click();
    await wait(()=>find(".matrix-text mark")?.textContent===quote);
    fill("state","conflict");
    fill("note","Contradictory readings");
    action("save").click();
    await wait(()=>cell("A")?.dataset.state==="conflict");
    check(history[0].raw===""&&!history[0].confirmed,"stale measurement/confirmation leaked");
    cell("A").click();
    await wait(()=>field("history")?.options.length===2);
    fill("history",String(history[1].revision));
    check(field("raw").value==="0"&&action("save").disabled&&!action("use-candidate"),"cannot inspect read-only historical value");
    action("close").click();
    fill("condition","Daytime");
    action("row").click();
    await wait(()=>find('[data-condition="Daytime"]'));
    find('[data-export="Duration"]').click();
    action("export").click();
    await wait(()=>find('[role="status"]').textContent.includes("summary.bib"));
    check(!exported.quotes&&exported.fields.join(",")==="Cooling"&&find('[role="status"]').textContent.includes("summary.csv"),"wrong export selection");
    stale=true;
    action("reload").click();
    await wait(()=>cell("A")?.dataset.stale==="true");
    check(find(".matrix-sheet").scrollWidth>=find(".matrix-sheet").clientWidth&&
      document.querySelector("#lab-content").scrollWidth<=document.querySelector("#lab-content").clientWidth+1,"narrow overflow");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch(error){await fetch("/report",{method:"POST",body:String(error.stack||error)});}
};
