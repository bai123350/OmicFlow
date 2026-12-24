"use strict";

window.KagentStudyActions = ({el,button,tr}) => {
  const row = () => el("div","","desk-row");
  const note = text => el("p",text,"desk-small");
  const label = (text,placeholder,max=128) => {
    const input=el("input","");
    input.placeholder=placeholder;
    input.setAttribute("aria-label",text);
    input.required=true;
    input.maxLength=max;
    return input;
  };
  const group = title => {
    const node=el("details","");
    node.append(el("summary",title));
    return node;
  };
  const submit = (form,text,fn) => {
    const action=el("button",text,"study-submit");
    action.type="submit";
    form.append(action);
    form.onsubmit=e=>{e.preventDefault();fn();};
    return action;
  };
  function intake(root,a,load) {
    const m=a.monitor;
    if(!m)return;
    const base=()=>({id:a.active,revision:a.revision});
    const form=el("form","","desk-row");
    const input=label(tr("公开检索主题","Public topic"),tr("公开主题，例如城市绿地与气温","Public topic, e.g. urban trees and heat"));
    input.id="study-topic";
    form.append(input);
    const send=submit(form,tr("联合检索","Search across sources"),()=>{
      if(input.value.trim()) void load({action:"discover",...base(),request:crypto.randomUUID(),question:input.value.trim()});
    });
    send.disabled=!!(m.paused||m.search);
    const state=row();
    const busy=m.search==="fetching"?tr("正在检索","Searching"):m.search?tr("等待检索","Queued"):m.pending?tr("等待复核","Review pending"):"";
    if(busy) state.append(el("strong",busy));
    if(m.error)state.append(el("span",m.error,"desk-warning"));
    if(m.paused)state.append(note(tr("已暂停新检索和自动复核。已发出的请求仍会归档。","Paused. Outstanding requests can still finish.")));
    const seen=m.service_seen;
    if(seen)state.append(note(tr("常驻进程上次在线 · ","Background service last seen · ")+new Date(seen*1000).toLocaleString()));
    if(a.active)state.append(button(m.paused?tr("恢复自动复核","Resume"):tr("暂停自动复核","Pause"),()=>load({action:"monitor",...base(),paused:!m.paused})));
    root.append(form,note(tr("向已启用的文献和数据服务发送公开检索词，同时查找反例。项目数据文件仅在本机检查。","Public terms go to enabled literature and dataset services, including counterevidence queries. Project files are checked locally.")),state);
    const recent=row();
    for(const [kind,title] of [["discovery",tr("检索与数据","Discovery")],["analysis",tr("分析与图表","Analysis")],["validation",tr("验证计划","Validation plan")],["observation",tr("观测对照","Observations")],["briefing",tr("本次变化","Changes")]]){
      const latest=a.versions.find(v=>v.kind===kind);
      if(!latest)continue;
      recent.append(button(title+" · v"+latest.id,()=>jump(latest.id)));
    }
    root.append(recent);
  }
  function jump(id){
    const drawer=document.getElementById("study-versions");
    const item=drawer?.querySelector('[data-version="'+Number(id)+'"]');
    if(!item)return;
    drawer.open=item.open=true;
    item.querySelector("summary")?.focus();
    item.scrollIntoView({block:"nearest"});
  }
  function results(item,v,ctx){
    const d=v.data;
    if(!d.searches)return;
    const lanes={primary:tr("主题检索","Primary"),counter:tr("反例线索","Counterevidence"),dataset:tr("数据","Datasets")};
    const state={ok:tr("已返回","Returned"),empty:tr("零命中","Empty"),failed:tr("失败","Failed"),
      disabled:tr("未启用","Disabled"),blocked:tr("已阻止","Blocked"),budget:tr("超出预算","Budget limit")};
    const trail=group(tr("检索记录","Search log")+" · "+d.budget.used_pages+"/"+d.budget.max_pages);
    for(const [i,s] of d.searches.entries()){
      const more=s.has_more===true?tr(" · 还有下一页"," · More pages"):"";
      const block=group((i+1)+" · "+lanes[s.lane]+" / "+s.database+" · "+(state[s.status]||s.status)+" · "+s.returned+more);
      block.append(el("p",s.query),note([s.started,s.finished,s.reason].filter(Boolean).join("\n")));
      if(s.excluded_retracted||s.omitted)block.append(note(tr("撤回排除 / 省略 · ","Retracted / omitted · ")+s.excluded_retracted+" / "+s.omitted));
      trail.append(block);
    }
    trail.append(note(tr("重复记录 · ","Duplicates · ")+d.duplicates));
    if(d.exclusions?.length)trail.append(el("pre",JSON.stringify(d.exclusions,null,2)));
    item.append(trail);
    const local=d.datasets.filter(x=>x.databases.includes("local"));
    const choices=group(tr("数据准入","Dataset eligibility")+" · "+d.datasets.length);
    choices.open=local.length>0;
    const tags={blocked:tr("受限或不合格","Blocked"),metadata_only:tr("仅元数据","Metadata only"),exploratory:tr("可探索","Exploratory")};
    const independence={overlap:tr("存在重叠","Overlap"),unknown:tr("独立性未知","Independence unknown"),disjoint:tr("同一命名空间内未发现重叠","Disjoint within namespace")};
    for(const x of [...local,...d.datasets.filter(x=>!local.includes(x))]){
      const box=group((tags[x.eligibility]||x.eligibility)+" · "+x.title);
      box.append(el("p",independence[x.independence]||x.independence),note((x.reasons||[]).join("\n")));
      for(const key of ["url","version","license","access","quality","matrix_sha256","samples_sha256","subject_comparisons","related_papers","declared_repository_matches"]){
        if(x[key]!=null)box.append(note(key+" · "+(typeof x[key]==="string"?x[key]:JSON.stringify(x[key]))));
      }
      if(x.eligibility==="exploratory" && local.includes(x) && !d.validation_warning && !ctx.a.monitor?.paused){
        const info=note(tr("仅执行已登记且与数据、方法及环境完全匹配的流程。","Requires a registered, locked match for both files and the method."));
        let request=crypto.randomUUID();
        const run=button(tr("运行已锁定的两组比较","Run locked comparison"),async()=>{
          if(!run.isConnected)return;
          run.disabled=true;
          info.textContent=tr("正在核对配方与输入…","Matching recipe and inputs…");
          try{
            const r=await window.KagentExperiments.startComparison(ctx.scope,x.matrix_sha256,x.samples_sha256,ctx.a.active,request);
            if(!run.isConnected)return;
            info.textContent=tr("运行已登记 · ","Run registered · ")+r.run_id;
            await ctx.load();
          }catch(e){info.textContent=String(e);run.disabled=false;}
        });
        box.append(info,run);
      }
      choices.append(box);
    }
    const papers=group(tr("候选文献","Candidate papers")+" · "+d.papers.length);
    papers.append(note(tr("反例检索命中仅为候选，仍需核对原文。","Counter-query hits are candidates only.")));
    for(const [i,p] of d.papers.entries()){
      const card=group((i+1)+" · "+p.title);
      card.append(note([...p.databases,...p.lanes.map(x=>lanes[x])].join(" · ")),el("p",p.detail||""),note(p.url||""));
      if(p.related_datasets?.length)card.append(note(tr("关联数据 · ","Related data · ")+JSON.stringify(p.related_datasets)));
      for(const s of p.sources||[])card.append(note("#"+s.search+" · "+s.database+" · "+(s.record.url||"")));
      papers.append(card);
    }
    item.append(choices,papers);
  }
  function chart(item,v){
    const r=v.data.receipt,lock=v.data.recipe?.environment_lock;
    const measured=r?.environment?.sha256;
    const ok=lock&&measured&&lock.sha256===measured;
    item.append(note(ok?tr("执行环境与锁匹配 · ","Environment matches · ")+measured:
      lock?tr("已指定环境，尚无匹配的成功证明。","Lock requested. No verified match yet."):tr("此次运行未锁定环境。","Environment not locked.")));
    if(!ok || r.status!=="succeeded" || !r.comparison || v.data.validation_warning)return;
    const c=r.comparison;
    const panel=el("div","","study-plot");
    const format=value=>Number(value.toPrecision(5)).toString();
    const caption=tr("均值差与标准误","Mean difference and standard error")+" · "+c.groups[1]+" − "+c.groups[0]+" ("+c.unit+")";
    panel.append(el("strong",caption),note(tr("各组样本数 ","Group sizes ")+c.sizes.join(" / ")+tr(" · 已逐行复算，仅作描述性比较。"," · Recomputed per row. Descriptive only.")));
    const full=el("pre","");
    full.setAttribute("aria-live","polite");
    const limit=Math.max(...c.points.map(p=>Math.max(Math.abs(p.effect),p.se)))||1;
    for(const p of c.points){
      const point=button("",()=>{
        full.textContent=[p.feature+" · "+c.unit, ...c.groups.map((g,i)=>g+" · n="+c.sizes[i]+" · "+tr("均值 ","mean ")+p.means[i]+" · "+tr("样本方差 ","variance ")+p.variances[i]),
          "effect = "+p.effect+" · SE = "+p.se,"effects.csv · "+tr("第 "+p.row+" 行","row "+p.row)+" · "+c.table_sha256,
          tr("矩阵第 ","Matrix row ")+p.row+" · "+c.matrix_sha256,tr("样本表 · ","Samples · ")+c.samples_sha256,
          tr("运行 · ","Run · ")+v.origin+" · v"+v.id,tr("代码 · ","Code · ")+r.script_sha256,tr("环境 · ","Environment · ")+measured].join("\n");
      });
      point.className="study-point";
      const track=el("span","","study-axis");
      const bar=el("span","","study-bar");
      bar.style.width=Math.abs(p.effect/limit*48)+"%";
      bar.style.left=(50+Math.min(0,p.effect/limit*48))+"%";
      track.append(bar);
      point.append(el("span",p.feature),track,el("span",format(p.effect)+" ± "+format(p.se)));
      panel.append(point);
    }
    full.textContent=tr("选择任一行，查看样本范围、数值、表格行号和输入指纹。","Select a row for values, file locations and fingerprints.");
    panel.append(full);
    item.append(panel);
  }

  function validate(item,v,ctx){
    const d=v.data,a=ctx.a;
    const apply=op=>ctx.load({action:"validate",id:a.active,revision:a.revision,op});
    if(["validation","observation","briefing","notice","analysis"].includes(v.kind)){
      for(const [field,title] of [["explanations",tr("待验证的解释","Proposed explanations")],["predictions",tr("待检验的预测","Predictions")],["controls",tr("对照条件","Controls")],
        ["gaps",tr("限制","Limitations")],["changes",tr("变化","Changes")]]){
        if(d[field]?.length){
          item.append(el("strong",title));
          for(const text of d[field])item.append(el("p",text));
        }
      }
      if(d.omitted)item.append(note(tr("较早的变化请查阅历史记录 · ","Earlier changes in history · ")+d.omitted));
      if(d.ranges?.length)item.append(note(tr("预测区间 · ","Predicted ranges · ")+JSON.stringify(d.ranges)));
      if(d.metric)item.append(note([d.metric,d.unit,d.value??d.expected,d.observed_at,d.source,d.qc].filter(x=>x!=null).join(" · ")));
      if(d.reason)item.append(note(d.source+"\n"+d.reason));
      for(const ref of d.evidence||[]){
        const text=tr("依据 v","Source v")+ref.version+" · "+ref.locator;
        const control=a.versions.some(x=>x.id===ref.version)?button(text,()=>jump(ref.version)):note(text+" · "+ref.digest);
        item.append(control);
      }
      if(d.template && !d.validation_warning){
        const entry=group(tr("导入真实观测","Import observations"));
        const template=JSON.stringify(d.template,null,2);
        const file=label(tr("项目根目录下的文件名","Project file name"),"observation-"+v.id+".json",240);
        file.value=file.placeholder;
        const form=el("form","","desk-row");
        form.append(file);
        submit(form,tr("导入并对照","Import and compare"),()=>apply({kind:"import",plan:v.id,file:file.value.trim()}));
        entry.append(note(tr("在项目根目录保存 UTF-8 JSON。填写真实来源、带时区的观测时间、数值及质控状态（pass / fail / unknown）。按实际记录核对输入、参数和指纹。","Save UTF-8 JSON in the project folder. Supply the real source, zoned timestamp, value and QC (pass / fail / unknown). Check inputs, parameters and fingerprints against the actual result.")),
          note(tr('更正相同来源和时间的观测时，先在旧观测登记更正，再将 supersedes 填为 {"version":旧版本号,"digest":"旧版本指纹"}。','To replace an observation at the same source and time, report a correction on the original and set supersedes to its version and digest.')),
          el("pre",template),button(tr("复制格式","Copy template"),async e=>{
            try{await navigator.clipboard.writeText(template);e.target.textContent=tr("已复制","Copied");}
            catch{e.target.textContent=tr("请选中上方内容复制","Select and copy the text above");}
          }),form);
        item.append(entry);
      }
    }
    if(!["analysis","discovery","literature","hypothesis","observation","validation"].includes(v.kind))return;
    if(d.validation_warning && v.kind!=="discovery")return;
    if(d.pending||(v.kind==="analysis"&&(!d.receipt||d.receipt.status==="running")))return;
    const info=group(tr("登记更正、撤回或反证","Report a correction, withdrawal or counterevidence"));
    const form=el("form","","desk-row");
    const state=el("select","");
    state.setAttribute("aria-label",tr("变更类型","Change type"));
    for(const [value,text] of [["corrected",tr("更正","Correction")],["withdrawn",tr("撤回","Withdrawal")],["contradicted",tr("反证","Counterevidence")]]){
      const option=el("option",text);option.value=value;state.append(option);
    }
    const target=el("select","");
    target.setAttribute("aria-label",tr("受影响的来源","Affected source"));
    const all=el("option",tr("整个版本","Whole revision"));all.value="";target.append(all);
    if(v.kind==="literature")for(const s of window.KagentStudyView.sources(v)){
      const opt=el("option","["+s.id+"] "+s.title);opt.value=String(s.id);target.append(opt);
    }
    if(v.kind==="discovery" && Array.isArray(d.papers))d.papers.forEach((paper,index)=>{
      const opt=el("option","["+(index+1)+"] "+paper.title);
      opt.value=String(index+1);
      target.append(opt);
    });
    const source=label(tr("来源","Source"),tr("来源编号或链接","Record ID or URL"),512);
    const reason=label(tr("原因","Reason"),tr("说明发生了什么","What changed?"),1024);
    form.append(state);
    if(target.options.length>1)form.append(target);
    form.append(source,reason);
    submit(form,tr("保存变更","Save report"),()=>apply({kind:"notice",target:v.id,source_id:Number(target.value)||null,state:state.value,source:source.value,reason:reason.value}));
    info.append(note(tr("记录为待核实报告。相关判断将暂停引用，保留历史版本。","Recorded as unverified. Affected interpretations will be withheld. History is preserved.")),form);
    item.append(info);
  }
  function decorate(item,v,ctx){
    if(!ctx.a||v.data.hidden||v.data.damaged)return;
    if(v.kind==="discovery")results(item,v,ctx);
    if(v.kind==="analysis")chart(item,v);
    validate(item,v,ctx);
  }
  return {decorate,intake};
};
