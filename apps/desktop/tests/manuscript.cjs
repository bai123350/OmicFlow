module.exports = async function manuscript() {
  const check = (ok, msg) => { if (!ok) throw Error(msg); };
  const wait = async fn => {
    for (let n=0; n<100; n++) {
      if (fn()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error("Manuscript did not settle: " + document.querySelector("#professional-lab")?.textContent);
  };
  try {
    await projectDocument();
    const project = {name:"Research", path:"C:\\Papers"};
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1, 1);
    const invoke = window.__TAURI__.core.invoke;
    const snapshots = [];
    const options = [{label:"River <img id=unsafe>",url:"https://doi.org/10.1234/river",version:23,digest:"e".repeat(64),kind:"literature",locator:"2"}];
    let exports=0;
    window.__TAURI__.core.invoke = async (cmd,args) => {
      if (cmd !== "manuscript_workspace") return invoke(cmd,args);
      check(args.projectPath === project.path && args.sessionId === 1, "wrong scope");
      const {action,revision,draft}=args.request;
      if (action === "save") {
        check(revision === snapshots.length,"stale base");
        snapshots.push({revision:revision+1, draft:structuredClone(draft),created:"2026-03-11",digest:"a".repeat(64)});
      }
      if (action === "export") exports++;
      return {sources:options, versions:snapshots.toReversed().map(({revision,created})=>({revision,created})),
        current:action==="read" && revision?snapshots[revision-1]:snapshots.at(-1),path:action==="export"?"reports/paper.md":null};
    };
    const find = id => document.getElementById(id);
    const fill = (id, value) => {find(id).value=value; find(id).dispatchEvent(new Event("input",{bubbles:true}));};
    await wait(()=>find("open-professional")&&!find("open-professional").hidden);
    find("open-professional").click();
    find("professional-lab").querySelector('[data-lab-page="manuscript"]').click();
    await wait(()=>find("paper-title"));
    fill("paper-title","River study");
    fill("paper-text","Findings from a pilot");
    check(/无引用|uncited/.test(find("paper-audit").textContent),"uncited claim not highlighted on edit");
    find("paper-add-source").click();
    find("paper-type").value="figure";
    fill("paper-caption","Sites");
    find("paper-add-display").click();
    check(!find("unsafe"),"rendered source as HTML");
    find("paper-save").click();
    await wait(()=>snapshots.length===1 && !find("paper-save").disabled);
    const section = snapshots[0].draft.sections[0];
    check(section.citations[0].version===23 && section.displays[0].kind==="figure","evidence and figure missing");
    fill("paper-text","Revised");
    find("paper-save").click();
    await wait(()=>snapshots.length===2 && !find("paper-save").disabled);
    find("paper-revision").value="1";
    find("paper-revision").dispatchEvent(new Event("change"));
    await wait(()=>find("paper-text")?.value==="Findings from a pilot");
    find("paper-export").click();
    await wait(()=>exports===1 && find("professional-lab").textContent.includes("paper.md"));
    const dialog=find("professional-lab");
    check(dialog.scrollWidth<=dialog.clientWidth+1,"overflow on narrow screens");
    window.OmicFlowLab.update({projectPath:null,sessionId:null,turns:[]});
    check(!dialog.open && !dialog.textContent.includes("River study"),"did not clear old project");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch(error) {await fetch("/report",{method:"POST",body:String(error.stack||error)});}
};
