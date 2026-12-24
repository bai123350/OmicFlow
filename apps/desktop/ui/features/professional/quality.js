"use strict";
window.OmicFlowLab.register({
  id:"quality",title:["质量评估","Quality"],
  mount(root,{tr,invoke,projectPath,sessionId,active,signal}){
    function el(tag,text="",cls=""){const e=document.createElement(tag);e.textContent=text;e.className=cls;return e;}
    const note=t=>el("p",t,"lab-muted");
    const group=(cls,...nodes)=>{const e=el("div","",cls);e.append(...nodes);return e;};
    function button(id,label,onclick,primary=false){
      const e=el("button",label,primary?"lab-primary":"");e.type="button"; e.dataset.action=id;e.onclick=onclick;return e;
    }
    const calc=(n,total)=>total?n+" / "+total+"  ·  "+(100*n/total).toFixed(1)+"%":tr("暂无样本","No observations");
    const tile=(label,summary,...nodes)=>group("lab-panel lab-stack",el("strong",label),el("div",summary,"quality-count"),...nodes);
    const grid=(...nodes)=>group("quality-grid",...nodes);
    let page,epoch=0;
    const error=el("div","","lab-error"),body=group("lab-stack"),picker=el("select"),scope=note("");
    error.setAttribute("role","alert");
    const start=button("evaluate",tr("运行离线评估","Evaluate offline"),()=>load({action:"evaluate",study:page.study,nonce:crypto.randomUUID()}),true);
    const latest=button("reload",tr("最新记录","Latest"),()=>load());
    const older=button("older",tr("更早记录","Older"),()=>load({action:"read",before:page.history.at(-1).id}));
    picker.setAttribute("aria-label",tr("评估记录","Evaluation"));
    const tools=group("lab-row",picker,latest,older);
    root.append(group("lab-stack",group("lab-row",el("h3",tr("科研质量评估","Research quality")),start),scope,
      note(tr("运行固定样例，同时核对本机稿件、筛选和预登记记录。仅保存样例结果及统计，不会调用模型或启动远端实验。",
        "Check fixed cases, manuscript, screening and protocols. Saves only case results and counts. No models or remote experiments.")),tools,error,body));
    const titles={citation:tr("引用识别","Citations"),evidence:tr("证据判定","Evidence"),replication:tr("复算核验","Repeat checks")};
    const yes=b=>b?tr("接受","Accept"):tr("拒绝","Reject");
    function show(){
      const i=picker.selectedIndex;
      const r=page.history[i];
      body.replaceChildren();
      if(!r){body.append(note(tr("尚未评估。","No runs yet.")));return;}
      if(r.invalid){body.append(el("p",tr("记录完整性异常，无法比较。","Record integrity check failed."),"lab-error"));return;}
      const {benchmark:b,manuscript:m,screening:s,protocols:p}=r;
      const previous=page.history[i+1]?.benchmark;
      const compare=previous?.version===b.version;
      body.append(el("h4",tr("固定样例 · ","Fixed cases · ")+b.version+" · "+r.build+" · "+b.elapsed_ms.toFixed(2)+" ms"),
        note(tr("百分比为与预设答案一致的用例占比，包含应拒绝的反例。原句能定位，结论方向仍需人工核查。",
          "Agreement with reference decisions includes negative tests. Locating the quote does not establish its meaning.")));
      const cards=grid();
      for(const [k,title] of Object.entries(titles)){
        const cases=b.cases.filter(c=>c.category===k);
        const passed=cases.filter(c=>c.pass).length;
        const fp=cases.filter(c=>!c.pass&&c.actual).length;
        cards.append(tile(title,calc(passed,cases.length),note(tr("误接收 ","False accepts ")+fp+
          tr(" · 误拒绝 "," · False rejects ")+(cases.length-passed-fp))));
      }
      body.append(cards);
      const details=el("details");
      details.open=b.passed!==b.total;
      details.append(el("summary",tr("逐条核对 ","Inspect cases ")+b.passed+" / "+b.total));
      for(const c of b.cases){
        const prior=compare&&previous.cases.find(old=>old.id===c.id);
        const trend=prior&&prior.pass!==c.pass?(c.pass?tr(" · 已修复"," · Recovered"):tr(" · 新增偏差"," · Regression")):"";
        details.append(group("quality-case",el("strong",c.id+" · "+c.label,c.pass?"":"lab-error"),
          note(tr("预期 ","Expected ")+yes(c.expected)+tr(" · 实际 "," · Actual ")+yes(c.actual)+trend)));
      }
      body.append(details,el("h4",tr("保存时的实际记录","Records at evaluation")));
      const real=grid();
      if(m)real.append(tile(tr("稿件引用可定位率","Matched references")+" · v"+m.revision,calc(m.located,m.total),
        note(tr("含图表来源。手工引用 ","Includes displays. Manual sources ")+m.manual)),
        tile(tr("有依据的章节","Sections with linked evidence"),calc(m.sections-m.missing.length,m.sections),
          note(tr("未匹配章节序号 ","Unmatched section numbers ")+(m.missing.join(", ")||"—"))));
      else real.append(note(tr("当前项目暂无稿件。","No project manuscript.")));
      if(s)real.append(tile(tr("筛选进度 · 第 ","Screening · #")+s.round,calc(s.decided,s.total),
        note(tr("曾修改 ","Revised ")+s.revised+tr(" · 来源待核 "," · Blocked ")+s.blocked)),
        tile(tr("人工决定与当前建议不同","Human vs current suggestion"),calc(s.overrides,s.decided)));
      else real.append(note(tr("当前课题暂无筛选。","No screening for this study.")));
      if(r.matrix?.total){
        const n=r.matrix.counts;
        real.append(tile(tr("已核对的报告值 / 全部单元格","Confirmed reported values / all cells"),
          calc(n.confirmed||0,r.matrix.total),note(tr("未确认 ","Unconfirmed ")+(n.unconfirmed||0)+
            tr(" · 未报告 "," · Not reported ")+(n.absent||0)+tr(" · 未读到 "," · Unread ")+(n.unread||0)),
          note(tr("冲突 ","Conflicts ")+(n.conflict||0)+tr(" · 来源失效 "," · Stale ")+(n.stale||0))));
      }
      body.append(real,el("h4",tr("当前会话的预登记验证","Preregistered checks in this session")));
      const protocols=grid();
      for(const [key,label] of [["repeat",tr("同输入复算","Repeat")],["independent",tr("独立输入验证","Separate input")]]){
        const counts=p.counts[key]||{};
        const completed=(counts.within||0)+(counts.outside||0);
        const all=Object.values(counts).reduce((a,v)=>a+v,0);
        protocols.append(tile(label,calc(counts.within||0,completed),
          note(tr("容差内 / 完整可比较 · 总数 ","Within tolerance / comparable · total ")+all+
            tr(" · 其余 "," · Other ")+(all-completed)),
          note(Object.entries(counts).map(([k,v])=>k+" × "+v).join(" · "))));
      }
      body.append(protocols,note(tr("无法读取的登记 ","Unreadable protocols ")+p.unavailable+
        tr("。失败、待运行和不完整的记录不计入可比较分母。另用输入仍需人工确认样本独立。",
          ". Failed, pending or incomplete results are not comparable. Check sample independence separately.")));
    }
    async function load(request={action:"read"}){
      const n=++epoch;
      start.disabled=latest.disabled=older.disabled=picker.disabled=true;error.textContent="";
      try{
        const data=await invoke("research_quality",{projectPath,sessionId,request});
        if(!active()||n!==epoch)return;
        page=data;
        scope.textContent=tr("会话 #","Session #")+sessionId+tr(" · 课题 "," · Study ")+(page.study??"—");
        picker.replaceChildren();
        for(const item of page.history)picker.add(new Option("#"+item.id+" · "+(item.created||"—"),item.id));
        picker.hidden=!page.history.length;older.hidden=!page.more;
        show();
      }catch(e){if(active()&&n===epoch)error.textContent=String(e);}
      finally{if(active()&&n===epoch){start.disabled=!page;latest.disabled=picker.disabled=false;older.disabled=!page?.more;}}
    }
    picker.onchange=show;
    document.addEventListener("kagent:study-changed",()=>{page=null;body.replaceChildren();picker.replaceChildren();scope.textContent="";load();},{signal});
    return load();
  }
});
