module.exports = async function subscriptions() {
  const original=window.__TAURI__.core.invoke;
  const project={name:"降水调查",path:"C:\\rain"};
  const entries=[];
  let checks=0;
  window.__TAURI__.core.invoke=async(name,args)=>{
    if (args?.projectPath===project.path && args?.sessionId===1) {
      if (name==="research_subscriptions") return structuredClone(entries);
      if (name==="manage_research_subscription") {
        const change=args.change;
        if (change.action==="create") entries.push({...change,id:"watch",checked:null,next_check:1000,updates:[],paused:false});
        else if (change.action==="pause") entries[0].paused=change.paused;
        else if (change.action==="delete") entries.pop();
        return structuredClone(entries);
      }
      if (name==="check_research_subscription") {
        checks++;
        entries[0].updates=[{created:1234,kind:"correction",impact:[{study:2,version:41}],
          paper:{title:"<img src=x>",doi:"10.1234/rain",notices:[{kind:"correction",doi:"10.1234/notice"}]}}];
        return structuredClone(entries);
      }
    }
    return original(name,args);
  };
  const find=s=>document.querySelector('[data-page="subscriptions"] '+s);
  const waitFor=async s=>{
    for (let i=0;i<70;i++) {
      if (find(s)) return find(s);
      await new Promise(resolve=>setTimeout(resolve,25));
    }
    throw Error("Missing "+s);
  };
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1,1);
    window.OmicFlowLab.open("subscriptions");
    (await waitFor('[name="kind"]')).value="doi";
    find('[name="term"]').value="10.1234/rain";
    find('[data-action="subscribe"]').click();
    const check=await waitFor('[data-action="check"]:enabled');
    if (checks || entries[0].term!=="10.1234/rain" || entries[0].kind!=="doi") throw Error("Explicit subscription only");
    check.click();
    const result=await waitFor('[data-event="correction"]');
    if (!result.textContent.includes("v41") || !result.textContent.includes("10.1234/notice") || find("img"))
      throw Error("The alert must show the notice and exact affected archive version safely");
    find('[data-action="pause"]').click();
    await waitFor('[data-action="resume"]');
    if (checks!==1 || find('[data-action="check"]:enabled')) throw Error("Paused checks");
    find('[data-action="resume"]').click();
    await waitFor('[data-action="check"]:enabled');
    find('[data-action="delete"]').click();
    (await waitFor('[data-action="confirm-delete"]')).click();
    await waitFor('[data-empty="true"]');
    if (entries.length) throw Error("Subscription was not deleted");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch (error) {
    await fetch("/report",{method:"POST",body:String(error.stack||error)});
  }
};
