"use strict";

(() => {
  const view = window.KagentStudyView;
  const tr = (zh,en) => window.KagentLocale.text(zh,en);
  const root = document.getElementById("study-archive");
  const el = (tag,text,css="") => {
    const node = document.createElement(tag);
    node.className = css;
    node.translate = false;
    node.textContent = text;
    return node;
  };
  const button = (text,fn) => {
    const b = el("button",text);
    b.type="button";
    b.onclick=fn;
    return b;
  };
  const tools=window.KagentStudyActions({el,button,tr});
  const peerReview=window.KagentPeerReview({el,tr,save:saveReview});
  let scope, archive, epoch=0, history=false,timer;
  const fetch = (scope,options={}) => window.KagentNavigation.invoke("study_archive",{...scope,...options});
  function reset() {
    clearTimeout(timer);
    ++epoch;
    scope=archive=null;
    history=false;
    root.replaceChildren();
  }
  function record(v) {
    const item=el("details","");
    item.dataset.version=v.id;
    const name = {literature:tr("文献","Literature"),analysis:tr("分析","Analysis"),
      workflow:tr("协作","Workflow"),hypothesis:tr("假设","Hypothesis"),discovery:tr("联合检索","Discovery"),
      validation:tr("验证计划","Validation plan"),observation:tr("观测对照","Observation"),notice:tr("变更报告","Notice"),briefing:tr("变化简报","Briefing")}[v.kind];
    const line = el("summary",name+" · "+view.title(v));
    const stamp=el("p",tr("会话 ","Chat ")+v.session+" · v"+v.id+" · "+new Date(v.created).toLocaleString(),"desk-small");
    const text=view.brief(v,()=>{
      item.ontoggle=()=>{
        if(item.open&&item.isConnected&&scope&&scope.sessionId===v.session)
          window.KagentHypothesisResult.disclose(scope,[v.origin],item);
      };
    });
    item.append(line,stamp,el("p",text));
    if(v.data.validation_warning)item.classList.add("study-withheld");
    tools.decorate(item,v,{a:archive,load,scope});
    if (v.peer?.incomplete) item.append(el("p",tr("部分意见不可用或超出最近 64 条。","Some reviews are unavailable or beyond the latest 64."),"desk-warning"));
    if (v.peer && v.kind==="analysis") item.append(peerReview(v,null));
    for (const [index,claim] of view.claims(v).entries()) {
      const box=el("div","","study-claim");
      box.append(el("strong",claim.text));
      if (claim.conditions) box.append(el("p",tr("适用条件 · ","Conditions · ")+claim.conditions));
      if (claim.gaps.length) box.append(el("p",claim.gaps.join(" · "),"desk-warning"));
      for (const q of claim.quotes) {
        if (q.relation==="contradicts") box.append(el("strong",tr("相反证据","Counterevidence"),"desk-warning"));
        box.append(el("blockquote","["+q.source_id+"] "+q.quote));
        if (q.condition) box.append(el("p",q.condition,"desk-small"));
      }
      if(v.peer && v.kind==="literature") box.append(peerReview(v,index,claim));
      item.append(box);
    }
    if(v.kind==="literature")for (const s of view.sources(v)) {
      const paper=el("details","");
      paper.dataset.source=s.id;
      paper.append(el("summary","["+s.id+"] "+s.title));
      paper.append(el("p",s.level+(s.truncated ? tr(" · 已截断"," · Truncated") : "")+(s.page?" · p."+s.page:""),"desk-small"));
      paper.append(el("p",s.text||tr("未留存可读原文。","No retained excerpt.")));
      for (const url of s.urls) paper.append(el("p",url,"desk-small"));
      item.append(paper);
    }
    for (const msg of v.data.messages||[]) {
      item.append(el("strong",msg.specialist?.name||msg.workflow?.title||"Agent"),el("p",msg.instructions),
        el("blockquote",msg.reply||tr("未返回","No response")));
    }
    const raw=el("details","");
    const {validation_warning,template,...body}=v.data;
    raw.append(el("summary",tr("原始记录与校验值","Receipt and fingerprint")),el("pre",v.origin+"\nSHA-256 · "+v.digest+"\n"+JSON.stringify(body,null,2)));
    item.append(raw);
    return item;
  }
  function render(){
    root.replaceChildren();
    const header=el("div","","desk-row");
    header.append(el("strong",tr("跨会话课题档案","Study archive")));
    if (archive.studies.length) {
      const select=el("select","");
      select.setAttribute("aria-label",tr("当前归档课题","Active study"));
      for(const s of archive.studies){
        const option=el("option",s.title+" · #"+s.id);
        option.value=s.id;
        select.append(option);
      }
      select.value=String(archive.active);
      select.onchange=()=>load({action:"select",id:Number(select.value)});
      header.append(select);
    }
    const form=el("form","","desk-row");
    form.hidden=true;
    const input=el("input","");
    input.placeholder=tr("研究问题或课题名称","Question or study title");
    input.required=true;
    input.maxLength=96;
    input.setAttribute("aria-label",input.placeholder);
    const save=el("button",tr("创建","Create"));
    save.type="submit";
    form.append(input,save);
    form.onsubmit=e=>{e.preventDefault(); if(input.value.trim()) void load({action:"create",title:input.value.trim()});};
    header.append(button(tr("新课题","New study"),()=>{form.hidden=!form.hidden;if(!form.hidden)input.focus();}));
    const latest=archive.versions.find(v=>!["validation","briefing"].includes(v.kind))||archive.versions[0];
    const brief=el("p",view.brief(latest,()=>{
      if(scope.sessionId===latest.session)window.KagentHypothesisResult.disclose(scope,[latest.origin],root);
    }),"study-brief");
    root.append(header,form,brief);
    const changes=archive.versions.find(v=>v.kind==="briefing");
    if(changes && changes!==latest)root.append(el("p",view.brief(changes),"desk-small"));
    tools.intake(root,archive,load);
    const drawer=el("details","");
    drawer.id="study-versions";
    drawer.append(el("summary",tr("查看依据和历史版本","Show evidence and revisions")));
    const actions=el("div","","desk-row");
    actions.append(button(history?tr("仅每项最新版","Latest per item"):tr("包含历史版本","Include previous versions"),()=>{
      history=!history;void load();
    }));
    const confirm=el("div",tr("删除这份课题档案的全部版本？原始会话与运行记录保留。","Delete every archived revision? Chats and runs will remain."),"desk-warning");
    confirm.hidden=true;
    confirm.append(button(tr("取消","Cancel"),()=>confirm.hidden=true),button(tr("确认删除","Delete archive"),()=>{
      void load({action:"delete",id:archive.active,revision:archive.revision});
    }));
    if(archive.active)actions.append(button(tr("删除档案","Delete archive"),()=>confirm.hidden=false));
    drawer.append(actions,confirm);
    drawer.append(...archive.versions.map(record));
    if (archive.more) drawer.append(button(tr("更早记录","Earlier records"),()=>load(null,true)));
    root.append(drawer);
  }
  function poll(token){
    clearTimeout(timer);
    const m=archive?.monitor;
    if(!m || m.paused || m.error || !scope)return;
    if(!m.search && !m.pending && !archive.versions.some(v=>v.kind==="analysis"&&!v.data.validation_warning&&
      (!v.data.receipt||v.data.receipt.status==="running")))return;
    timer=setTimeout(()=>{
      if(epoch!==token)return;
      if(root.querySelector("form:focus-within, form[data-edited]"))return poll(token);
      void load();
    },3000);
  }
  // The target can be on an older page. Fetch just below its upper cursor
  // and update the opinion in place, preserving open evidence and other drafts.
  async function saveReview(v,op){
    if(!scope || !archive?.versions.includes(v) || root.inert)return false;
    const token=++epoch;
    const action={action:"validate",id:archive.active,revision:archive.revision,op};
    root.inert=true;
    try {
      const next=await fetch(scope,{action,before:v.id+1,history});
      if(token!==epoch)return false;
      if(next.revision===archive.revision)
        throw Error(tr("相同意见已存在，未重复保存。","This review is already on file. No duplicate was added."));
      const updated=next.versions.find(x=>x.id===v.id && x.digest===v.digest);
      const saved=updated?.peer?.entries[0];
      if(next.active!==archive.active || !saved || saved.session!==scope.sessionId ||
        ["claim","reviewer","decision","reason"].some(field=>saved[field]!==op[field]))
        throw Error(tr("无法核对保存结果，请刷新课题。","Could not confirm the save. Refresh the study."));
      archive.revision=next.revision;
      v.peer=updated.peer;
      return true;
    } finally {
      if(token===epoch) {
        root.inert=false;
        poll(token);
      }
    }
  }
  async function load(action=null,more=false){
    if(!scope)return;
    const token=++epoch;
    const open=document.getElementById("study-versions")?.open;
    const expanded=[...root.querySelectorAll("[data-version][open]")].map(d=>d.dataset.version);
    const before=more?archive.versions.at(-1).id:null;
    root.inert=true;
    try{
      const next=await fetch(scope,{action,before,history});
      if(token!==epoch)return;
      if(more && (archive.active!==next.active||archive.revision!==next.revision))return load();
      if(more) next.versions.unshift(...archive.versions);
      archive=next;
      if(action)document.dispatchEvent(new Event("kagent:study-changed"));
      render();
      document.getElementById("study-versions").open=!!open && !action;
      if(!action)for(const id of expanded){
        const entry=root.querySelector('[data-version="'+id+'"]');
        if(entry)entry.open=true;
      }
      poll(token);
    }catch(e){
      if(token===epoch){
        const error=el("p",String(e),"desk-warning");
        error.setAttribute("role","alert");
        if(action&&archive){
          root.querySelector("[role=alert]")?.remove();
          root.prepend(error);
        }else root.replaceChildren(error,button(tr("重新读取","Reload"),()=>load()));
      }
    }finally{if(token===epoch)root.inert=false;}
  }
  function refresh(current){
    if(scope!==current)reset();
    scope=current;
    return load();
  }
  root.addEventListener("input",e=>{
    const form=e.target.closest("form");
    if(form)form.dataset.edited="true";
  });
  window.KagentStudies={refresh,reset,fetch,record};
})();
