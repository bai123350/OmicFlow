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
  let scope, archive, epoch=0, history=false;
  const fetch = (scope,options={}) => window.KagentNavigation.invoke("study_archive",{...scope,...options});
  function reset() {
    ++epoch;
    scope=archive=null;
    history=false;
    root.replaceChildren();
  }
  function record(v) {
    const item=el("details","");
    item.dataset.version=v.id;
    const name = {literature:tr("文献","Literature"),analysis:tr("分析","Analysis"),
      workflow:tr("协作","Workflow"),hypothesis:tr("假设","Hypothesis")}[v.kind];
    const line = el("summary",name+" · "+view.title(v));
    const stamp=el("p",tr("会话 ","Chat ")+v.session+" · v"+v.id+" · "+new Date(v.created).toLocaleString(),"desk-small");
    item.append(line,stamp,el("p",view.brief(v)));
    for (const claim of view.claims(v)) {
      const box=el("div","","study-claim");
      box.append(el("strong",claim.text));
      if (claim.conditions) box.append(el("p",tr("适用条件 · ","Conditions · ")+claim.conditions));
      if (claim.gaps.length) box.append(el("p",claim.gaps.join(" · "),"desk-warning"));
      for (const q of claim.quotes) {
        if (q.relation==="contradicts") box.append(el("strong",tr("相反证据","Counterevidence"),"desk-warning"));
        box.append(el("blockquote","["+q.source_id+"] "+q.quote));
        if (q.condition) box.append(el("p",q.condition,"desk-small"));
      }
      item.append(box);
    }
    for (const s of view.sources(v)) {
      const paper=el("details","");
      paper.dataset.source=s.id;
      paper.append(el("summary","["+s.id+"] "+s.title));
      paper.append(el("p",s.level+(s.truncated ? tr(" · 已截断"," · Truncated") : "")+(s.page?" · p."+s.page:""),"desk-small"));
      paper.append(el("p",s.text||tr("未留存可读原文。","No retained excerpt.")));
      for (const url of s.urls) paper.append(el("p",url,"desk-small"));
      item.append(paper);
    }
    if (v.kind==="analysis" && !v.data.hidden && !v.data.damaged) {
      item.append(el("p",tr("按回执归档，环境未锁定。","Archived from receipt. Environment not locked."),"desk-small"));
    }
    for (const msg of v.data.messages||[]) {
      item.append(el("strong",msg.specialist?.name||msg.workflow?.title||"Agent"),el("p",msg.instructions),
        el("blockquote",msg.reply||tr("未返回","No response")));
    }
    const raw=el("details","");
    raw.append(el("summary",tr("原始记录与校验值","Receipt and fingerprint")),el("pre",v.origin+"\nSHA-256 · "+v.digest+"\n"+JSON.stringify(v.data,null,2)));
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
    const brief=el("p",view.brief(archive.versions[0]),"study-brief");
    root.append(header,form,brief);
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
  async function load(action=null,more=false){
    if(!scope)return;
    const token=++epoch;
    const open=document.getElementById("study-versions")?.open;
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
    }catch(e){
      if(token===epoch)root.replaceChildren(el("p",String(e),"desk-warning"),button(tr("重新读取","Reload"),()=>load()));
    }finally{if(token===epoch)root.inert=false;}
  }
  function refresh(current){
    if(scope!==current)reset();
    scope=current;
    return load();
  }
  window.KagentStudies={refresh,reset,fetch,record};
})();
