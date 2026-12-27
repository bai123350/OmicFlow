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
    const selection={session:1,language:"python",revision:7,cell_id:"85cf2815-bec5-4310-b191-a0d73d81ed66",count:3,part:"text",sha256:"9".repeat(64)};
    const output={selection,content:"metric\tvalue\n<img id=output-injection>\t42"};
    let previews=0;
    const options = [{label:"River <img id=unsafe>",url:"https://doi.org/10.1234/river",version:23,digest:"e".repeat(64),kind:"literature",locator:"2"}];
    let exports=0, archived=false, withdrawn=false, rechecks=0;
    window.__TAURI__.core.invoke = async (cmd,args) => {
      if (cmd !== "manuscript_workspace") return invoke(cmd,args);
      check(args.projectPath === project.path && args.sessionId === 1, "wrong scope");
      const {action,revision,draft}=args.request;
      if(action==="notebook")return [selection];
      if(action==="preview_output"){
        check(args.request.selection.cell_id===selection.cell_id,"unstable cell identity");
        previews++;
        return output;
      }
      if (action === "save") {
        check(revision === snapshots.length,"stale base");
        draft.checklists=[{version:23,facets:[
          {question:"North",source_ids:[2],failed_indexes:0,pending_indexes:0,more_pages:true},
          {question:"South",source_ids:[],failed_indexes:1,pending_indexes:0,more_pages:true},
          {question:"West",source_ids:[],failed_indexes:0,pending_indexes:0,more_pages:false}]}];
        snapshots.push({revision:revision+1, draft:structuredClone(draft),created:"2026-03-11",digest:"a".repeat(64)});
      }
      if (action === "export") exports++;
      if (action==="read" && revision) rechecks++;
      return {sources:archived?[]:options, additional_sources:archived&&!withdrawn?options:[],
        publication_notices:archived&&!withdrawn?{[options[0].url]:["retraction"]}:{},
        versions:snapshots.toReversed().map(({revision,created})=>({revision,created})),
        current:action!=="save" && revision?snapshots[revision-1]:snapshots.at(-1),path:action==="export"?"reports/paper.md":null};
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
    check(find("paper-recheck").disabled,"rechecking could discard edits");
    check(find("paper-audit").textContent.includes("1/2"),"missing artifact should count as a gap");
    find("paper-save").click();
    await wait(()=>snapshots.length===1 && !find("paper-save").disabled);
    check(find("paper-facets").open&&find("paper-facets").textContent.includes("1/3")&&
      find("paper-facets").querySelector(".lab-error").textContent.includes("South"),"missing facet or false negative");
    const section = snapshots[0].draft.sections[0];
    check(section.citations[0].version===23 && section.displays[0].kind==="figure","evidence and figure missing");
    fill("paper-text","Revised");
    find("paper-save").click();
    await wait(()=>snapshots.length===2 && !find("paper-save").disabled);
    archived=true;
    find("paper-revision").value="1";
    find("paper-revision").dispatchEvent(new Event("change"));
    await wait(()=>find("paper-text")?.value==="Findings from a pilot");
    check(find("paper-source").options.length===0 && find("paper-audit").textContent.includes("1/2"),
      "older cited version must stay matched without expanding the picker");
    check(/撤稿通知|Retraction notice/.test(find("paper-audit").textContent) &&
      /撤稿通知|Retraction notice/.test(document.querySelector(".paper-grid").textContent),
      "local notice missing from checklist or citation");
    find("paper-audit").open=true;
    document.querySelector("#paper-audit [data-section='1']").click();
    check(document.activeElement===find("paper-source"),"jump did not focus flagged references");
    withdrawn=true;
    find("paper-recheck").click();
    await wait(()=>rechecks===2 && find("paper-audit").textContent.includes("0/2"));
    check(find("paper-revision").value==="1" && snapshots.length===2,"rechecking changed revision");
    check(/档案待核对|Unmatched records/.test(find("paper-audit").textContent),"withdrawn source stayed verified");
    check(!/撤稿通知|Retraction notice/.test(find("paper-audit").textContent),"stale subscription warning");
    find("paper-export").click();
    await wait(()=>exports===1 && find("professional-lab").textContent.includes("paper.md"));
    check(find("paper-revision").value==="1","export switched to latest revision");
    check(!previews,"opening a manuscript must not query result payloads");
    find("paper-choose-output").click();
    await wait(()=>find("paper-preview-output"));
    find("paper-preview-output").click();
    await wait(()=>find("paper-output-caption"));
    check(document.querySelector(".paper-output pre").textContent===output.content&&!find("output-injection"),"output rendered as markup");
    fill("paper-output-caption","Selected table");
    find("paper-cite-output").click();
    check(find("paper-audit").textContent.includes("1/3")&&find("paper-export").disabled,"output coverage or dirty state missing");
    find("paper-save").click();
    await wait(()=>snapshots.length===3&&!find("paper-save").disabled);
    check(snapshots[2].draft.sections[0].displays[1].output.content===output.content,"snapshot missing from saved version");
    check(previews===1&&document.querySelector(".paper-output small").textContent.includes(selection.sha256),"reloaded without pinned output");
    const dialog=find("professional-lab");
    check(dialog.scrollWidth<=dialog.clientWidth+1,"overflow on narrow screens");
    archived=withdrawn=false;
    find("paper-recheck").click();
    await wait(()=>find("paper-source")?.options.length===1);
    const locate=(start,end,page)=>{
      find("paper-text").setSelectionRange(start,end);
      fill("paper-page",String(page));
      fill("paper-quote","Source excerpt "+page);
      find("paper-add-locator").click();
    };
    fill("paper-text","📏One\nTwo");
    locate(2,5,4);
    locate(6,9,9);
    fill("paper-text","Two\n📏One");
    find("paper-save").click();
    await wait(()=>snapshots.length===4&&!find("paper-save").disabled);
    const inline=snapshots[3].draft.sections[0];
    check(inline.citations.length===1&&inline.anchors[0].offset===1&&inline.anchors[0].line===1&&
      inline.anchors[1].line===0&&inline.anchors[1].page===9,"paragraph move mixed up citation locators");
    fill("paper-text","Two\nTwo\n📏One");
    check(/位置不明确|Ambiguous/.test(dialog.textContent),"ambiguous match must be reselected");
    fill("paper-text","Two\n📏One");
    find("paper-save").click();
    check(snapshots.length===4,"deleting a duplicate silently moved its citation to the remaining sentence");
    function reattach(start,end) {
      find("paper-text").setSelectionRange(start,end);
      document.querySelector(".paper-grid span.lab-error").parentElement.querySelector("button").click();
    }
    reattach(0,3);
    find("paper-save").click();
    await wait(()=>snapshots.length===5&&!find("paper-save").disabled);
    fill("paper-text","Two\n📏One\nTwo");
    reattach(0,3);
    locate(10,13,14);
    fill("paper-text","Two\n📏One");
    check(document.querySelectorAll(".paper-grid span.lab-error").length===2,
      "deleting a cited duplicate transferred a page to the wrong paragraph");
    reattach(0,3);
    document.querySelector(".paper-grid span.lab-error").parentElement.querySelectorAll("button")[1].click();
    find("paper-save").click();
    await wait(()=>snapshots.length===6&&!find("paper-save").disabled);
    check(snapshots[5].draft.sections[0].anchors.map(a=>a.page).join()==="4,9","manual resolution lost page numbers");
    window.OmicFlowLab.update({projectPath:null,sessionId:null,turns:[]});
    check(!dialog.open && !dialog.textContent.includes("River study"),"did not clear old project");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch(error) {await fetch("/report",{method:"POST",body:String(error.stack||error)});}
};
