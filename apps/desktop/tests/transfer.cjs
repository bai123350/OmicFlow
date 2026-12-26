module.exports = async function transfer(){
  const check = (b,msg)=>{if(!b) throw Error(msg);};
  const find = id => document.getElementById("transfer-"+id);
  const wait = async cond => {
    for(let i=0;i<120;i++) {
      if(cond()) return;
      await new Promise(resolve=>setTimeout(resolve,20));
    }
    throw Error("Timeout "+document.querySelector("#professional-lab")?.textContent);
  };
  try {
    await projectDocument();
    const project={name:"P",path:"C:\\Transfer"};
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1,1);
    const original=window.__TAURI__.core.invoke;
    const digest="a".repeat(64);
    const artifacts=[{name:"winter.png",version:2,sha256:"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",sections:["v1 · North"],source_digest:digest,bytes:null}];
    const reviews=[], actions=[];
    window.__TAURI__.core.invoke=async (name,args)=>{
      if(name!=="project_transfer") return original(name,args);
      check(args.projectPath===project.path && args.sessionId===1,"wrong scope");
      const r=args.request;
      actions.push(r.action);
      if(r.action==="inventory") return artifacts;
      if(r.action==="export") {
        check(r.attachments[0]?.title===artifacts[0].sha256&&r.attachments[0].content==="YWJj","lost original");
        check(!r.notebooks,"Notebook code must be opt-in");
        return {path:"reports/project.json"};
      }
      if(r.action==="inspect") return {papers:1,records:1,reviews:0,digest,artifacts};
      if(r.action==="import") check(r.digest===digest && r.file==="fixture","changed package");
      if(r.action==="review") {
        check(r.review.digest===digest && r.review.revision===1 && r.review.reason==="Verify","wrong target");
        reviews.push(r.review);
      }
      return {papers:[{revision:1,digest,title:"<img id=pirate>"}],reviews,records:actions.includes("import")?
        [{kind:"journal",title:"Notes",content:"<img id=pirate>"}]:[]};
    };
    window.OmicFlowLab.open("transfer");
    await wait(()=>find("export"));
    find("inventory").click();
    await wait(()=>document.querySelector('[data-page="transfer"] details')?.textContent.includes("North"));
    const select=(input,text)=>{
      const transfer=new DataTransfer();
      transfer.items.add(new File([text],"winter.png"));
      input.files=transfer.files;
      input.dispatchEvent(new Event("change"));
    };
    const detail=document.querySelector('[data-page="transfer"] details');
    select(detail.querySelector("input"),"abd");
    await wait(()=>detail.querySelector(".lab-error"));
    select(detail.querySelector("input"),"abc");
    await wait(()=>!detail.querySelector(".lab-error"));
    select(find("binaries"),"abc");
    find("export").click();
    await wait(()=>document.body.textContent.includes("reports/project.json"));
    const files=new DataTransfer();
    files.items.add(new File(["fixture"],"project.json"));
    find("file").files=files.files;
    find("file").dispatchEvent(new Event("change"));
    await wait(()=>find("import")&&!find("import").disabled);
    check(!actions.includes("import"),"must inspect without writing");
    find("import").click();
    await wait(()=>find("records")?.textContent.includes("Notes"));
    check(!document.getElementById("pirate"),"HTML injection");
    find("reviewer").value="Alice";
    find("reason").value="Verify";
    find("review").click();
    await wait(()=>reviews.length===1 && find("reviews").textContent.includes("Alice"));
    await fetch("/report",{method:"POST",body:"ok"});
  } catch(error){await fetch("/report",{method:"POST",body:String(error.stack||error)});}
};
