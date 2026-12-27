module.exports = async function screening() {
  const check=(test,message)=>{ if(!test) throw Error(message); };
  const find=selector=>document.querySelector('[data-page="screening"] '+selector);
  const wait=async test=>{
    for(let n=0;n<120;n++) {
      if(test()) return;
      await new Promise(resolve=>setTimeout(resolve,20));
    }
    throw Error("Screening timeout "+document.querySelector("#lab-content").textContent.slice(0,800));
  };
  const input=(selector,value)=>{
    const el=find(selector);
    el.value=value;
    el.dispatchEvent(new Event(el.tagName==="SELECT"?"change":"input",{bubbles:true}));
  };
  const action=name=>find('[data-action="'+name+'"]');
  const project={name:"Sites",path:"C:\\Sites"};
  const original=window.__TAURI__.core.invoke;
  const digest="a".repeat(64);
  const created="2026-01-02T01:00:00Z";
  const snapshots=[22,21].map(version=>({version,digest,kind:"discovery",question:"Sites "+version,created,count:3}));
  const rows=["a","b","c"].map((id,i)=>({
    id,title:"<img id=attack> Study "+id,urls:["https://doi.org/10.1234/"+id],blocked:i===2,
    suggestion:i?"review":"include",quote:i?"":"12 sites",reason:i?"No abstract":"Matched",
    decision:"pending",history:[],sources:[{version:21,digest,locator:"2",database:"Crossref",
      level:i?"bibliography":"abstract",text:i?"":"We sampled 12 sites.",page:null}],
  }));
  const rounds=[],known=[];
  let revision=4;
  let delayed;
  const calls=[];
  window.__TAURI__.core.invoke=async(name,args)=>{
    if(name!=="study_screening") return original(name,args);
    check(args.projectPath===project.path&&args.sessionId===1,"project scope");
    const r=args.request;
    calls.push(r);
    if(r.action!=="read"){
      check(r.revision===revision&&r.study===5,"incorrect optimistic revision");
      if(r.action==="lock_known"){
        check(r.entries==="DOI:10.1234/X\nPMID:456"&&r.after===0&&r.round==null,"wrong lock");
        known.push({id:1,cutoff:20,count:2,created});
        return {known};
      }
      if(r.action==="check_known"){
        check(r.id===1&&r.version===21&&!r.entries&&r.round===1,"wrong check");
        return {total:2,found:1,included:1,cited:null,version:21,round:1,rows:[
          {identifier:"doi:10.1234/x",locators:["2"],first:"no_manuscript",reason:"<img id=unsafe-known>"},
          {identifier:"pmid:456",first:"not_found"}]};
      }
      if(r.action==="export") return {path:"reports/sites.csv"};
      if(r.action==="export_csl") return {path:"reports/sites.csl.json"};
      if(r.action==="zotero"&&!r.selected) {
        check(r.entries[0].key==="Smith-2026"&&r.entries[0].doi==="10.1234/a"&&!JSON.stringify(r).includes("private"),
          "unexpected citation key or private attachment");
        return {preview:[{id:"a",status:"available"},{id:"b",status:"occupied"}]};
      }
      revision++;
      if(r.action==="create"){
        const all={records:2,reports:2,studies:2};
        rounds.unshift({...r,round:rounds.length+1,created,paused:false,rows:structuredClone(rows),
          identity:{pins:{a:"left",b:"right"},candidates:[{ids:["a","b"],score:75}],all,included:all,history:[]}});
        if(r.independent) rounds[0].rows[0].review={state:"waiting",pin:"v21",submitted:[],votes:[]};
      } else {
        check(r.round===rounds[0].round,"read-only round was mutated");
        if(r.action==="assess"){
          check(r.ballot.pin==="v21"&&r.ballot.seat==="first"&&r.ballot.id==="a"&&r.ballot.decision==="exclude","incorrect review submission");
          rounds[0].rows[0].review.submitted.push("first");
        } else if(r.action==="identity"){
          check(r.pair.pins.join()==="left,right"&&r.pair.relation==="same_study","lost pair version");
          rounds[0].identity.history.push({...r.pair,latest:true});
          rounds[0].identity.candidates=[];
        } else if(r.action==="zotero"){
          check(r.selected.join(",")==="0","unconfirmed mapping applied");
          rounds[0].rows[0].zotero_key=r.entries[0].key;
        } else if(r.action==="unlink") {
          check(r.id==="a"&&r.key==="Smith-2026","wrong citation mapping unlinked");
          delete rounds[0].rows[0].zotero_key;
        } else if(r.action==="pause") rounds[0].paused=r.paused;
        else if(r.action==="decide"){
          for(const row of rounds[0].rows.filter(v=>r.ids.includes(v.id))){
            row.decision=r.decision;
            row.history.push({decision:r.decision,reason:r.reason,created});
          }
        } else if(r.action==="extend"){
          check(r.versions.join(",")==="22","extend sends new versions only");
          rounds[0].versions.push(22);
          const paper=rounds[0].rows[0];
          paper.sources.push({...paper.sources[0],database:"OpenAlex",version:22,blocked:true});
        } else throw Error("Unexpected action "+r.action);
      }
    }
    if(delayed) await delayed;
    const current=(r.action==="read"&&r.round?rounds.find(v=>v.round===r.round):rounds[0])||null;
    const available=rounds.length?snapshots.slice(0,1):snapshots;
    return structuredClone({study:5,title:"A study",revision,rounds,snapshots:available,current,known});
  };
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1,1);
    window.OmicFlowLab.open("screening",{version:21});
    await wait(()=>find('[name="include"]'));
    find('[name="known-papers"]').closest("details").open=true;
    input('[name="known-papers"]',"DOI:10.1234/X\nPMID:456");
    action("lock-known").click();
    await wait(()=>action("check-known"));
    check(!find('[name="known-papers"]').value,"clear locked identifiers");
    check(find('[data-version="21"]').checked&&!find('[data-version="22"]').checked,"wrong source preselection");
    input('[name="include"]',"sites");
    input('[name="exclude"]',"wetlands");
    action("create").click();
    await wait(()=>find('[data-paper="a"]'));
    check(find('[data-version="21"]')?.checked,"cannot see the pinned snapshot after newer search results");
    check(rounds[0].versions.join(",")==="21"&&rounds[0].exclude==="wetlands","snapshot not pinned");
    check(!find("#attack")&&find('[data-paper="a"]').textContent.includes("12 sites"),"unsanitized or missing quote");
    input('[name="order"]',"priority");
    check(find("[data-paper]").dataset.paper==="a","cold start must preserve snapshot order");
    action("all").click();
    input('[name="reason"]',"Check sites");
    check(action("include").disabled,"cannot include a blocked source");
    find('[data-select="c"]').click();
    action("include").click();
    await wait(()=>find('[data-count="include"]')?.textContent.includes("2"));
    check(calls.at(-1).ids.join(",")==="a,b"&&find('[data-paper="a"]').textContent.includes("Check sites"),"missing batch history");
    input('[name="known-version"]',"21");action("check-known").click();
    await wait(()=>find('[name="known-papers"]').closest("details").textContent.includes("pmid:456"));
    const audit=find('[name="known-papers"]').closest("details").textContent;
    check(audit.includes("1/2")&&audit.includes("不可核验")&&audit.includes("unsafe-known")&&!find("#unsafe-known"),"coverage, unknown stage or unsafe rendering");
    input('[name="relation"]',"same_study");
    input('[name="identityReason"]',"Trial registration matches");
    action("identity").click();
    await wait(()=>find('[name="pairs"]').closest("details").textContent.includes("Trial registration matches"));
    input('[name="decision"]',"pending");
    check(!find('[data-paper="a"]')&&find('[data-paper="c"]'),"filter did not hide decided papers");
    input('[name="decision"]',"all");
    action("pause").click();
    await wait(()=>action("resume"));
    check(!action("extend")||action("extend").disabled,"cannot extend paused round");
    check(!action("include")||action("include").disabled,"cannot decide on paused round");
    action("resume").click();
    await wait(()=>action("pause"));
    find('[data-version="22"]').click();
    action("extend").click();
    await wait(()=>find('[data-paper="a"]')?.textContent.includes("OpenAlex"));
    check(find('details[data-blocked="true"] summary')?.textContent.includes("OpenAlex"),"failed to label the flagged source");
    check(find('[data-count="include"]').textContent.includes("2"),"extension discarded decisions");
    rounds[0].rows.push({...rows[1],id:"d",title:"Unrelated"}, {...rows[1],id:"e",title:"Study"});
    const old=find(".screen-list");
    action("reload").click();
    await wait(()=>find(".screen-list")!==old);
    const callCount=calls.length;
    const order=()=>Array.from(find(".screen-list").children,p=>p.dataset.paper).join(",");
    check(order()==="a,b,c,e,d","rank failed or changed human decisions and blocked positions");
    input('[name="order"]',"original");
    check(order()==="a,b,c,d,e","unable to restore original order");
    input('[name="decision"]',"pending");
    input('[name="order"]',"priority");
    check(order()==="c,e,d","filtered rank should still use full-round labels");
    find(".screen-replay summary").click();
    await wait(()=>find('.screen-replay [data-read="2"]'));
    check(calls.length===callCount,"ranking or replay wrote to study");
    input('[name="decision"]',"all");
    const importKeys=json=>{
      const picker=find('[name="zotero"]');
      picker.closest("details").open=true;
      const transfer=new DataTransfer();
      transfer.items.add(new File([JSON.stringify(json)],"papers.json",{type:"application/json"}));
      picker.files=transfer.files;
      picker.dispatchEvent(new Event("change"));
    };
    const version=revision;
    importKeys({items:[{citationKey:"Smith-2026",DOI:"10.1234/a",attachments:["private"]},{citationKey:"Taken",PMID:"102"}]});
    await wait(()=>find('[data-match="available"]'));
    check(find('[data-match="occupied"]').disabled&&action("map-keys").disabled,"can bind occupied key");
    importKeys([{"citation-key":"Smith-2026",DOI:"10.1234/a",note:"private"},{"citation-key":"Taken",PMID:"102"}]);
    await wait(()=>find('[data-match="available"]'));
    check(revision===version,"file selection wrote mappings");
    find('[data-match="available"]').click();
    action("map-keys").click();
    await wait(()=>find('[data-paper="a"]')?.textContent.includes("Smith-2026"));
    action("export_csl").click();
    await wait(()=>find('[role="status"]')?.textContent.includes("sites.csl.json"));
    const confirm=window.confirm;
    window.confirm=()=>false;
    action("unlink").click();
    check(calls.at(-1).action==="export_csl","unlinked without confirmation");
    window.confirm=()=>true;
    action("unlink").click();
    window.confirm=confirm;
    await wait(()=>!action("unlink"));
    input('[name="include"]',"new rules");
    find('[name="independent"]').click();
    action("create").click();
    await wait(()=>find('[name="round"]')?.value==="2");
    check(find(".screen-batch").hidden&&find('[name="seat"]').value==="first","dual screening permits ordinary voting");
    input('[name="reviewer"]',"Alice");
    input('[name="vote"]',"exclude");
    input('[name="reviewReason"]',"Blinded decision");
    window.confirm=()=>true;
    action("assess").click();
    window.confirm=confirm;
    await wait(()=>find('[name="seat"]')?.value==="second");
    check(!find("[data-review]").textContent.includes("Blinded decision"),"first decision leaked");
    input('[name="decision"]',"dispute");
    check(!find("[data-paper]"),"single vote cannot open adjudication");
    input('[name="decision"]',"waiting");
    check(find('[data-paper="a"]')&&!find('[data-paper="b"]'),"independent ballot filter missing");
    check(find('[name="order"]').value==="original","new round inherited priority order");
    input('[name="round"]',"1");
    await wait(()=>find('[data-paper="a"]')?.textContent.includes("Check sites"));
    check(!find('[name="zotero"]'),"historic keys are editable");
    check(!action("pause")&&(!action("include")||action("include").disabled),"historical round is editable");
    action("export").click();
    await wait(()=>find('[role="status"]')?.textContent.includes("sites.csv"));
    check(find(".screen-list").scrollWidth<=find(".screen-list").clientWidth+1,"narrow list overflows");
    document.getElementById("lab-close").click();
    window.OmicFlowLab.open("screening",{study:99,round:1});
    await wait(()=>action("reload")&&find('[role="status"]')?.classList.contains("lab-error"));
    check(!find(".screen-list"),"a different study reused the same screening round number");
    let release;
    delayed=new Promise(resolve=>release=resolve);
    action("reload").click();
    window.OmicFlowLab.update({projectPath:null,sessionId:null,turns:[]});
    release();
    await new Promise(resolve=>setTimeout(resolve,50));
    check(!document.querySelector("#professional-lab").open&&!find(".screen-list"),"late read revived old project");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch(error){ await fetch("/report",{method:"POST",body:String(error.stack||error)}); }
};
