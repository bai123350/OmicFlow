"use strict";

// The message holds only a request ID. Results come from the host's current
// project, session and study, never from a search for similar message text.
window.OmicFlowJoint = (() => {
  const tr=(zh,en)=>window.KagentLocale.text(zh,en);
  const el=(tag,text,style)=>{
    const node=document.createElement(tag);
    if (text!=null) node.textContent=text;
    if (style) node.className=style;
    return node;
  };
  const pending=new Set(["queued","fetching","paused"]);
  let current, timer;
  function draw(card,value,view){
    const {state,version,study,papers=[],datasets=[]}=value;
    // Recheck a saved reply against its own batch. A changed article or
    // switched study must also retire the old copy/open buttons.
    const allowed=new Set([...papers,...datasets].filter(r=>!r.blocked).flatMap(r=>r.urls||[]));
    for(const {turn,row} of view.replays){
      if(turn.joint_origin===card.dataset.joint){
        row.dataset.jointValid=String(["partial","completed"].includes(state) &&
          turn.source_urls?.length>0 && turn.source_urls.every(url=>allowed.has(url)));
      }
    }
    const names={
      queued:tr("排队中","Queued"),fetching:tr("检索中","Searching"),paused:tr("已暂停","Paused"),
      partial:tr("部分返回","Partial"),completed:tr("已完成","Complete"),failed:tr("检索失败","Failed"),
      unavailable:tr("不在当前课题","Outside this study"),recheck:tr("待复核","Review needed"),
      error:tr("读取失败","Could not read receipt"),
    };
    const header=el("div",null,"joint-header");
    const title=el("strong",names[state]||names.error);
    title.setAttribute("role","status");
    header.append(title);
    if (study) header.append(el("span",tr("课题 #","Study #")+study));
    if (version) header.append(el("span",tr("归档 v","Archive v")+version));
    const refresh=el("button",tr("刷新回执","Refresh"),"receipt-replay");
    refresh.type="button";
    refresh.onclick=()=>{if(current===view) refreshAll();};
    header.append(refresh);
    card.dataset.state=state;
    card.replaceChildren(header,el("p",value.summary));
    if (state!=="partial" && state!=="completed") return;
    const notice=el("p",null,"doi-notice");
    notice.hidden=true;
    notice.setAttribute("role","alert");
    const group=(name,rows)=>{
      const details=el("details");
      details.append(el("summary",name+" · "+rows.length));
      for (const row of rows){
        const entry=el("div",null,"joint-entry");
        entry.append(el("span","["+row.id+"] "+row.title));
        if (row.blocked) {
          entry.append(el("small",tr("有变更记录，请先核对","Changed record, verify before use")));
        } else if (!row.urls?.length) {
          entry.append(el("small",tr("无可核对的外部链接","No verified external link")));
        } else {
          for (const url of row.urls){
            const pmid=/^https:\/\/pubmed\.ncbi\.nlm\.nih\.gov\/([1-9]\d{0,8})\/$/u.exec(url)?.[1];
            const line=pmid ? "PMID "+pmid+" · "+url :
              (url.startsWith("https://doi.org/")?"DOI：":"来源链接：")+url;
            const control=view.sourceControl(line,new Set([url]),true,notice);
            if(control) entry.append(control);
          }
        }
        details.append(entry);
      }
      card.append(details);
    };
    group(tr("主文献","Primary papers"),papers.filter(p=>p.primary));
    group(tr("反例线索（待核实）","Counterevidence leads (unverified)"),papers.filter(p=>p.counter));
    group(tr("数据集","Datasets"),datasets);
    card.append(notice);
    if (papers.some(p=>!p.blocked) && Number.isSafeInteger(version) && window.OmicFlowLab.has("screening")) {
      const screen=el("button",tr("筛选本批文献","Screen this batch"),"receipt-replay joint-screen");
      screen.type="button";
      screen.onclick=()=>{
        if (current===view && screen.isConnected) window.OmicFlowLab.open("screening",{version});
      };
      card.append(screen);
    }
  }

  async function check(view,cards){
    if (view!==current || document.hidden) return;
    const generation=++view.generation;
    const again=[];
    for (let i=0;i<cards.length;i+=10) {
      const slice=cards.slice(i,i+10);
      const requests=slice.map(card=>card.dataset.joint);
      let values;
      try {
        const data=await window.KagentNavigation.invoke("joint_search_receipts",{...view.scope,requests});
        values=new Map(data.map(item=>[item.request,item]));
      } catch {
        values=new Map();
      }
      if (view!==current || view.generation!==generation) return;
      const following=view.log.scrollTop+view.log.clientHeight>=view.log.scrollHeight-3;
      for (const card of slice){
        if (!card.isConnected) continue;
        const result=values.get(card.dataset.joint) || {state:"error",summary:tr("请刷新回执后重试。","Refresh to try again.")};
        if(!pending.has(result.state) || card.dataset.state!==result.state) draw(card,result,view);
        if(pending.has(result.state)) again.push(card);
      }
      if (following) view.log.scrollTop=view.log.scrollHeight;
    }
    if (again.length) timer=setTimeout(()=>check(view,again),1500);
  }

  function refreshAll(){
    clearTimeout(timer);
    if (!current) return;
    current.generation++;
    for (const {row} of current.replays) row.dataset.jointValid="false";
    for (const card of current.cards){
      card.dataset.state="loading";
      card.textContent=tr("核对检索回执…","Checking search receipt…");
    }
    void check(current,current.cards);
  }

  function sync({projectPath,sessionId},log,renderedTurns,sourceControl){
    const cards=[], replays=[];
    const ready=projectPath && Number.isSafeInteger(sessionId) && sessionId>0;
    for(const row of log.children){
      const turn=renderedTurns.get(row)?.turn;
      if(turn?.joint_origin){
        row.dataset.jointReplay=turn.joint_origin;
        if(!ready||!row.dataset.jointValid) row.dataset.jointValid="false";
        if(!row.querySelector(".joint-check")){
          row.append(el("small",tr("请在原课题的检索回执中核对当前可用链接。","Check the original study receipt for current links."),"joint-check"));
        }
        replays.push({row,turn});
        continue;
      }
      if(turn?.mode!=="study_discovery" || !turn.request_id) continue;
      let card=row.querySelector(".joint-receipt");
      if(!ready){card?.remove();continue;}
      if(!card){
        card=el("section",null,"joint-receipt");
        card.dataset.joint=turn.request_id;
        row.append(card);
      }
      cards.push(card);
    }
    if(current && current.scope.projectPath===projectPath && current.scope.sessionId===sessionId &&
       cards.length===current.cards.length && cards.every((card,i)=>current.cards[i]===card) &&
       replays.length===current.replays.length && replays.every(({row},i)=>current.replays[i].row===row)) return;
    if(!cards.length) for(const {row} of replays) row.dataset.jointValid="false";
    current=cards.length?{scope:{projectPath,sessionId},cards,replays,sourceControl,log,generation:0}:null;
    refreshAll();
  }
  document.addEventListener("kagent:study-changed",refreshAll);
  document.addEventListener("visibilitychange",()=>{if(!document.hidden)refreshAll();});
  return {sync};
})();
