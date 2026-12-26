"use strict";

window.OmicFlowLab.register({
  id:"passages", title:["原文回读","Saved passages"],
  async mount(root,{projectPath,sessionId,tr,invoke,active,signal}) {
    let expiry, version = 0;
    const make = (type,label) => {
      const el=document.createElement(type);
      if(label!=null) el.textContent=label;
      return el;
    };
    const button=(action,title,click)=>{
      const el=make("button",title);
      el.type="button";el.dataset.action=action;el.onclick=click;
      return el;
    };
    const date=t=>new Date(t*1000).toLocaleString();
    const status=make("p"), controls=make("div"), content=make("div");
    status.setAttribute("role","status");
    controls.className=content.className="lab-stack";
    root.append(make("h3",tr("本地原文回读","Read saved passages")),
      make("p",tr("授权后保存自动检索实际取得的 PubMed、arXiv 摘要，以及点击「读摘要」取得的 PubMed 摘要。只保存本项目、本会话的回读副本，最多 128 条、4 MiB。回读不会自动发送给模型。","After consent, keep PubMed and arXiv abstracts retrieved by automatic searches and PubMed abstracts opened with Read abstract. Local to this project and session, up to 128 items and 4 MiB. Reading does not send text to a model.")),
      controls,status,content);
    signal.addEventListener("abort",()=>clearTimeout(expiry),{once:true});

    async function request(payload,render){
      const token=++version;
      status.textContent=tr("正在核对…","Checking…");
      try{
        const result=await invoke("research_passages",{projectPath,sessionId,request:payload});
        if(!active()||token!==version)return;
        status.textContent="";
        render(result);
      }catch(e){if(active()&&token===version)status.textContent=String(e);}
    }
    function expireAt(seconds){
      clearTimeout(expiry);
      const check=()=>{
        const wait=seconds*1000-Date.now();
        if(!active())return;
        if(wait>0){expiry=setTimeout(check,Math.min(wait,86400000));return;}
        version++;
        content.replaceChildren();
        controls.replaceChildren(refresh);
        status.textContent=tr("授权已过期，请刷新。","Consent expired. Refresh to continue.");
      };
      check();
    }
    function update(payload){content.replaceChildren();request(payload,show);}
    const refresh=button("refresh",tr("刷新","Refresh"),()=>update({action:"list"}));
    function show({items,expires}){
      clearTimeout(expiry);
      controls.replaceChildren();
      content.replaceChildren();
      if(!expires){
        const days=make("select");
        days.setAttribute("aria-label",tr("授权期限","Consent period"));
        for(const n of [1,7,30])days.add(new Option(n+tr(" 天"," days"),String(n)));
        controls.append(days,button("allow",tr("授权保存至期限结束","Allow temporary storage"),
          ()=>update({action:"allow",days:Number(days.value)})),refresh);
        return;
      }
      controls.append(make("span",tr("授权及保存截止 ","Access and retention until ")+date(expires)),
        refresh,button("revoke",tr("撤回并清除本会话的回读副本","Revoke and clear saved passages"),()=>{
          if(window.confirm(tr("清除当前项目本会话的全部回读副本？原有检索回执保留。","Clear all saved passages for this project and session? Original search receipts remain.")))update({action:"revoke"});
        }));
      if(!items.length)content.append(make("p",tr("暂无可回读的摘要。完成自动检索或点击「读摘要」后请刷新。仅取得题录时不会生成副本。","No saved abstracts yet. Refresh after an automatic search or Read abstract. Bibliography-only results are excluded.")));
      else reader(items);
      expireAt(expires);
    }
    function reader(items){
      const select=make("select"), info=make("p"), start=make("input"), length=make("input"), body=make("pre");
      select.setAttribute("aria-label",tr("来源","Source"));
      for(const {info:{source},id} of items)select.add(new Option("#"+source.number+" · "+source.title+" · "+id.slice(0,8),id));
      for(const el of [start,length]){el.type="number";el.min=1;el.required=true;}
      start.name="offset";length.name="length";length.value="1000";length.max=2000;
      body.style.whiteSpace="pre-wrap";body.style.overflowWrap=info.style.overflowWrap="anywhere";
      const previous=button("previous",tr("上一段","Previous"),()=>read(Math.max(0,offset-span)));
      const next=button("next",tr("下一段","Next"),()=>read(end));
      let offset=0,end=0,span=1000;
      const clear=()=>{version++;body.textContent=status.textContent="";previous.disabled=next.disabled=true;};
      function choose(){
        clear();
        const {info:{source,origin},id,digest,chars,reads,accessed,offset,count}=items[select.selectedIndex];
        info.textContent=[origin||id,source.level,source.address,chars+tr(" 字符"," characters"),"SHA-256 "+digest,
          reads?tr("已读 ","Reads ")+reads+" · "+date(accessed)+" · "+(offset+1)+"–"+(offset+count):""].filter(Boolean).join(" · ");
        start.max=chars;start.value=(offset??0)+1;
      }
      function read(at){
        clear();
        start.value=at+1;
        if(!start.reportValidity()||!length.reportValidity())return;
        const {id,digest,chars}=items[select.selectedIndex];
        span=length.valueAsNumber;
        request({action:"read",id,digest,offset:at,count:span},result=>{
          offset=result.offset;end=result.end;
          status.textContent=(offset+1)+"–"+end+" / "+chars;
          body.textContent=result.text;
          previous.disabled=offset===0;next.disabled=end===chars;
          expireAt(result.expires);
        });
      }
      select.onchange=choose;start.oninput=length.oninput=clear;
      content.append(select,info,make("span",tr("起始字符（从 1 开始）","First character (1-based)")),start,
        make("span",tr("读取长度（最多 2000）","Length (up to 2000)")),length,
        button("read",tr("读取所选范围","Read range"),()=>read(start.valueAsNumber-1)),body,previous,next);
      choose();
    }
    update({action:"list"});
  }
});
