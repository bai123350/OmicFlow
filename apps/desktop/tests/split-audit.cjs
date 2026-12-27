module.exports=async function splitAudit(){
  try{
    await projectDocument();
    window.KagentNavigation.openWorkspace({name:"Heat",path:"C:\\Heat"});
    await window.KagentChat.selectSession(1,1);
    window.OmicFlowLab.open("split-audit");
    const root=document.querySelector('[data-page="split-audit"]');
    const field=name=>root.querySelector('[name="'+name+'"]');
    const upload=(name,text)=>{
      const dt=new DataTransfer();
      dt.items.add(new File([text],name+".csv"));
      field(name).files=dt.files;
      field(name).dispatchEvent(new Event("input",{bubbles:true}));
    };
    upload("split","sample_id,split\nA,train\nB,test");
    upload("manifest","sample_id,entity_id\nA,1\nB,1");
    await root.querySelector("button").onclick();
    if(!root.querySelector('[data-status="fail"]'))throw Error(root.textContent);
    upload("manifest","sample_id,entity_id\nB,2\nA,1");
    if(root.querySelector("[data-status]"))throw Error("stale file");
    await root.querySelector("button").onclick();
    if(!root.querySelector('[data-status="pass"]'))throw Error(root.textContent);
    field("mode").value="future";field("mode").dispatchEvent(new Event("input",{bubbles:true}));
    await root.querySelector("button").onclick();
    if(!root.querySelector('[data-status="pending"]'))throw Error(root.textContent);
    await fetch("/report",{method:"POST",body:"ok"});
  }catch(error){await fetch("/report",{method:"POST",body:String(error.stack||error)});}
};
