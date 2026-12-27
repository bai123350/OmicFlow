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
    const editor=el("details","","lab-panel");
    root.append(group("lab-stack",group("lab-row",el("h3",tr("科研质量评估","Research quality")),start),scope,
      note(tr("在本机运行固定样例和已核准的项目样例，核对稿件、筛选和预登记记录。不会调用模型或远端服务。",
        "Run fixed and approved project cases and check local records. No models or remote services.")),editor,tools,error,body));
    const titles={citation:tr("引用识别","Citations"),evidence:tr("证据判定","Evidence"),replication:tr("复算核验","Repeat checks")};
    const yes=b=>b?tr("接受","Accept"):tr("拒绝","Reject");
    const line=c=>[c.turn,c.tool,c.facet,c.page,c.failed?"fail":"ok"].join(" ");
    const formatCalls=rows=>rows.map(line).join("\n");
    function caseEditor(){
      const cases=page.cases||[],sources=new Map(cases.map(c=>[c.source.id,c.source]));
      for(const source of page.sources||[])sources.set(source.id,source);
      editor.replaceChildren(el("summary",tr("项目回归样例","Project regression cases")+" · "+cases.length+" / 50"));
      if(!sources.size){
        editor.append(note(tr("当前课题最近 60 条记录中没有退回、补证或检索失败的回执。","No returns, requests for evidence or failed searches among the last 60 records.")));
        return;
      }
      const pick=el("select"),form=group("lab-stack");
      const field=(caption,input)=>{const label=el("label",caption,"lab-stack");label.append(input);return label;};
      const decision={reject:tr("退回","Rejected"),needs_evidence:tr("补证","Needs evidence"),failure:tr("曾失败","Had failures")};
      for(const s of sources.values()){
        const item=cases.find(c=>c.source.id===s.id);
        pick.add(new Option("#"+s.id+" · "+decision[s.decision]+" → #"+s.target+(item?" · v"+item.revision+" "+item.spec.label:""),s.id));
      }
      editor.append(field(tr("本会话的复核或失败回执","Review or failed receipt in this session"),pick),form);
      for(const entry of Object.values(page.overlap||{})){
        const card=group("lab-stack",el("strong",tr("留出样例 #","Holdout #")+entry.source+" · "+(
          entry.state==="unchecked"?tr("材料未检查","Unchecked"):entry.eligible?tr("计入复核分","Included in adjusted score"):tr("未计入复核分","Outside adjusted score"))));
        const kinds={location:tr("同版本同位置","Same version and locator"),passage:tr("相同证据片段","Same passage"),
          similar:tr("相似材料","Similar text"),paper:tr("同一论文","Same paper")};
        for(const other of entry.matches)card.append(note(tr("训练样例 #","Training #")+other.source+" v"+other.revision+" · "+kinds[other.kind]));
        if(entry.state==="review"){
          const reason=el("select");
          reason.name="overlap-reason";
          const reasons={"":tr("选择复核依据","Review reason"),shared_evidence:tr("共享证据，排除","Exclude shared evidence"),
            different_question:tr("不同问题，保留","Keep distinct questions"),common_template:tr("仅模板相同，保留","Keep common template"),
            distinct_material:tr("不同材料，保留","Keep distinct material"),defer:tr("暂缓","Defer")};
          for(const [key,text] of Object.entries(reasons))reason.add(new Option(text,key));
          reason.value=entry.reason;
          const saveReview=button("review-overlap",tr("保存重叠复核","Save review"),()=>load({action:"review_overlap",
            review:{binding:entry.binding,study:page.study,revision:entry.revision,reason:reason.value}}));
          saveReview.disabled=true;
          reason.onchange=()=>{saveReview.disabled=!reason.value||entry.reason===reason.value;};
          card.append(group("lab-row",reason,saveReview));
        }
        editor.append(card);
      }
      pick.onchange=()=>{
        const source=sources.get(Number(pick.value)),item=cases.find(c=>c.source.id===source.id),spec=item?.spec;
        const text=(name,max)=>{const e=el("input");e.name=name;e.maxLength=max;e.value=spec?.[name]||"";return e;};
        const select=(name,choices,value)=>{const e=el("select");e.name=name;for(const [k,t] of Object.entries(choices))e.add(new Option(t,k));if(value!=null)e.value=value;return e;};
        const label=text("label",80),required=text("require",160),avoid=text("avoid",160),confirmed=el("input");
        const split=select("split",{holdout:tr("留出评估","Holdout"),train:tr("训练","Training")},spec?.split);
        split.disabled=!!item;
        const role=select("role",{support:tr("支持","Support"),counter:tr("反证","Counterevidence"),condition:tr("适用条件","Conditions")},spec?.role);
        const outcome=select("result",{ok:tr("成功","Success"),fail:tr("失败","Failure")},spec?.failed?"fail":"ok");
        const calls=el("textarea");
        calls.name="calls";calls.rows=6;calls.maxLength=4000;calls.value=formatCalls(spec?.expected||source.observed);
        confirmed.type="checkbox";
        function submit(archive){
          const expected=[];
          if(!archive&&calls.value.trim()){
            for(const row of calls.value.trim().split(/\r?\n/)){
              const match=/^(\d+)\s+([\w-]+)\s+(\d+)\s+(\d+)\s+(ok|fail)$/.exec(row.trim());
              if(!match){error.textContent=tr("请按示例核对每行的五项内容。","Check the five fields on each line.");return;}
              expected.push({turn:Number(match[1]),tool:match[2],facet:Number(match[3]),page:Number(match[4]),failed:match[5]==="fail"});
            }
          }
          load({action:"save_case",study:page.study,change:{source:source.id,digest:source.digest,revision:item?.revision||0,
            confirmed:confirmed.checked,spec:archive?null:{label:label.value.trim(),split:split.value,role:role.value,require:required.value.trim(),
              avoid:avoid.value.trim(),expected,failed:outcome.value==="fail"}}});
        }
        const save=button("save-case",tr("核准并保存新版本","Approve new version"),()=>submit(false),true);
        const archive=button("archive-case",tr("归档样例","Archive case"),()=>submit(true));
        save.disabled=archive.disabled=true;archive.hidden=!item;
        confirmed.onchange=()=>{save.disabled=archive.disabled=!confirmed.checked;};
        const confirmLabel=el("label","","lab-row");confirmLabel.append(confirmed,tr("我已核对预期和分组，并移除个人信息、路径及凭据。","I verified expectations and split and removed identifiers, paths and secrets."));
        form.replaceChildren(note(tr("仅记录分题分页请求。每行一次，依次为轮次、数据库、分题、页码、结果。编号从 1 开始，例如 2 crossref 1 1 ok。","Only facet page requests. One per line, using one-based turn, database, facet, page and status. Example 2 crossref 1 1 ok.")),
          el("strong",tr("原始调用（脱敏）","Observed calls (redacted)")),el("pre",formatCalls(source.observed)||"—","quality-trace"));
        if(!source.complete)form.append(note(tr("轨迹不全，回放将显示无法判断。","Incomplete trace. Replay will be inconclusive.")));
        form.append(field(tr("脱敏标签","Redacted label"),label),grid(field(tr("固定分组","Fixed split"),split),field(tr("证据类型","Evidence role"),role)),
          field(tr("预期调用顺序及次数","Expected calls in order"),calls),field(tr("预期最终检索结果","Expected final search result"),outcome),
          note(tr("可选的技能检查短语。训练组中要求出现的短语可用于生成技能草稿，留出组仅用于对照。","Optional skill checks. Training requirements can seed drafts. Holdout checks are reserved for comparison.")),
          grid(field(tr("必须出现","Required phrase"),required),field(tr("不得出现","Forbidden phrase"),avoid)),confirmLabel,group("lab-row",save,archive));
        form.oninput=e=>{if(e.target!==confirmed){confirmed.checked=false;confirmed.onchange();}};
      };
      pick.onchange();
    }
    function showReplay(cases){
      if(!cases?.length)return;
      const labels={duplicate:tr("多调","Duplicate"),extra:tr("额外调用","Unexpected"),early:tr("早调","Early"),late:tr("晚调","Late"),
        wrong_page:tr("错页","Wrong page"),status:tr("调用结果不同","Call status"),order:tr("乱序","Out of order"),missing:tr("漏调","Missing"),result:tr("最终结果不同","Final outcome")};
      body.append(el("h4",tr("项目样例回放","Project replay")));
      for(const c of cases){
        const status=c.pass==null?tr("轨迹不全，无法判断","Incomplete trace, unknown"):c.pass?tr("通过","Pass"):tr("偏差","Mismatch");
        const card=group("quality-case",el("strong",c.label+" · #"+c.source+" v"+c.revision+" · "+status,c.pass===false?"lab-error":""),
          note(tr("调用次数，预期 / 实际 ","Calls, expected / observed ")+c.expected+" / "+c.actual+" · "+c.hash.slice(0,12)));
        for(const err of c.errors)card.append(note(labels[err.kind]+(err.call?" #"+err.index+" · "+line(err.call):"")));
        body.append(card);
      }
    }
    function show(){
      const i=picker.selectedIndex;
      const r=page.history[i];
      body.replaceChildren();
      if(!r){body.append(note(tr("尚未评估。","No runs yet.")));return;}
      if(r.invalid){body.append(el("p",tr("记录完整性异常，无法比较。","Record integrity check failed."),"lab-error"));return;}
      const {benchmark:b,manuscript:m,screening:s,protocols:p}=r;
      const previous=page.history[i+1]?.benchmark;
      const compare=previous?.version===b.version;
      showReplay(r.replay);
      if(r.overlap&&r.replay?.length){
        const raw=r.replay.filter(c=>r.overlap[c.hash]&&c.pass!=null);
        const eligible=raw.filter(c=>r.overlap[c.hash].eligible);
        const score=rows=>calc(rows.filter(c=>c.pass).length,rows.length);
        body.append(note(tr("有完整轨迹的留出样例 · 原始 ","Complete holdouts · original ")+score(raw)+
          tr(" · 按当时材料复核后 "," · adjusted at evaluation ")+score(eligible)));
      }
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
      for(const [key,label] of [["repeat",tr("同输入复算","Repeat")],["independent",tr("独立输入候选","Separate input")],
          ["exploratory",tr("披露后探索","Exploratory")],["unknown",tr("披露史待核","Unknown exposure")]]){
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
      editor.inert=true;
      try{
        const data=await invoke("research_quality",{projectPath,sessionId,request});
        if(!active()||n!==epoch)return;
        page=data;
        scope.textContent=tr("会话 #","Session #")+sessionId+tr(" · 课题 "," · Study ")+(page.study??"—");
        picker.replaceChildren();
        for(const item of page.history)picker.add(new Option("#"+item.id+" · "+(item.created||"—"),item.id));
        picker.hidden=!page.history.length;older.hidden=!page.more;
        caseEditor();show();
      }catch(e){if(active()&&n===epoch)error.textContent=String(e);}
      finally{if(active()&&n===epoch){editor.inert=false;start.disabled=!page;latest.disabled=picker.disabled=false;older.disabled=!page?.more;}}
    }
    picker.onchange=show;
    document.addEventListener("kagent:study-changed",()=>{page=null;editor.replaceChildren();body.replaceChildren();picker.replaceChildren();scope.textContent="";load();},{signal});
    return load();
  }
});
