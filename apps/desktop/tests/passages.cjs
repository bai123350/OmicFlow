module.exports=async function passages(){
  const check=(ok,msg)=>{if(!ok)throw Error(msg);};
  const el=s=>document.querySelector('[data-page="passages"] '+s);
  const button=n=>el('[data-action="'+n+'"]');
  async function wait(fn){
    for(let i=0;i<120;i++){if(fn())return;await new Promise(resolve=>setTimeout(resolve,20));}
    throw Error(document.querySelector("#lab-content").textContent);
  }
  try{
    await projectDocument();
    const project={name:"Heat",path:"C:\\Heat"}, invoke=window.__TAURI__.core.invoke;
    const expires=Date.now()/1000+600, offsets=[];
    window.__TAURI__.core.invoke=async(name,args)=>{
      if(name!=="research_passages")return invoke(name,args);
      check(args.projectPath===project.path&&args.sessionId===1,"scope");
      const q=args.request;
      if(q.action==="list"||q.action==="revoke")return {items:[]};
      if(q.action==="allow")return {expires,items:[{id:"one",info:{origin:"",source:{title:"A",number:1,level:"摘要",address:"x"}},digest:"sha",chars:5}]};
      check(q.action==="read"&&q.digest==="sha"&&q.id==="one"&&q.count===3,"range");
      offsets.push(q.offset);
      return {expires,offset:q.offset,end:Math.min(q.offset+3,5),text:"你好abc".slice(q.offset,q.offset+3)};
    };
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1,1);
    window.OmicFlowLab.open("passages");
    await wait(()=>button("allow"));button("allow").click();
    await wait(()=>button("read"));
    check(!offsets.length&&!el("pre").textContent,"unrequested read");
    el('[name="length"]').value=3;button("read").click();
    await wait(()=>el("pre").textContent==="你好a");
    button("next").click();await wait(()=>el("pre").textContent==="bc");
    check(offsets.join()==="0,3"&&button("next").disabled,"range");
    window.confirm=()=>true;button("revoke").click();
    await wait(()=>button("allow"));
    check(!el("pre"),"previous text remained");
    await fetch("/report",{method:"POST",body:"ok"});
  }catch(e){await fetch("/report",{method:"POST",body:String(e.stack||e)});}
};
