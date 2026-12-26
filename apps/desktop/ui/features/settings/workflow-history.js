"use strict";

// Only structural information is imported. Original instructions, parameter
// values, file names, agent names and grants never enter an editable template.
window.OmicFlowWorkflowHistory = function mountHistory({invoke,create}) {
  const root=document.getElementById("wf-history");
  const tr=(zh,en)=>window.KagentLocale.text(zh,en);
  const labels={
    discovery:[tr("检查数据","Check data"),tr("核对数据结构、单位、缺失和适用范围，列出需要澄清的输入。","Check structure, units, missing values and scope. List missing inputs.")],
    analysis:[tr("分析","Analysis"),tr("按指定方法审阅分析结果，说明指标、限制和无法核实的假设。","Review the analysis using the given method. Explain metrics, limitations and unverified assumptions.")],
    literature:[tr("文献核对","Literature review"),tr("逐项核对来源及证据层级，列出支持和反对依据。","Check sources and evidence levels. Include supporting and contrary evidence.")],
    hypothesis:[tr("提出假设","Hypotheses"),tr("列出可检验预测、替代解释与反证条件。","List testable predictions, alternatives and falsification criteria.")],
    validation:[tr("验证计划","Validation"),tr("明确独立验证的指标、阈值和排除条件。","Specify independent validation metrics, thresholds and exclusions.")],
    observation:[tr("对照观测","Check observations"),tr("将观测与预期逐项核对，说明偏差。","Compare observations with predictions and explain discrepancies.")],
    briefing:[tr("汇总","Synthesis"),tr("合并各分支结果，标明矛盾、反证、依据及尚未解决的问题。","Combine branch results. Identify contradictions, counterevidence, sources and open questions.")],
    workflow:[tr("汇总任务","Review tasks"),tr("核对各项任务的输出与证据，汇总异同和局限。","Review task outputs and evidence. Summarize differences and limitations.")],
  };
  const make=(tag,text="")=>{const el=document.createElement(tag);el.textContent=text;return el;};
  function button(id,title,click){
    const el=make("button",title);
    el.type="button";el.dataset.action=id;el.onclick=click;
    return el;
  }
  const box=make("fieldset"),notice=make("p"),choices=make("div"),editor=make("div");
  const more=button("more",tr("更早的记录","Earlier records"),()=>load(false));
  const submit=button("draft",tr("转为可编辑草稿","Create editable draft"),build);
  const reload=button("reload",tr("读取当前课题","Load current study"),()=>load(true));
  notice.setAttribute("role","status");
  root.append(make("p",tr("从当前会话选择 1–8 条记录。只带入任务类型和可核对的依赖。请用通用名称填写输入、参数和方法。草稿不会启动实验或继承授权。","Select 1–8 records in this session. Import only task types and verified dependencies. Describe inputs, parameters and methods using generic names. Drafts cannot dispatch experiments or inherit permissions.")),box);
  box.append(reload,notice,choices,more,editor,submit);
  let generation=0,scope,revision,study,before;
  const records=new Map(),selected=new Map();
  function clear(){
    generation++;
    records.clear();selected.clear();scope=null;
    choices.replaceChildren();editor.replaceChildren();notice.textContent="";
    box.disabled=false;more.hidden=submit.hidden=true;
  }
  const current=()=>scope && scope.projectPath===history.state?.project?.path && scope.sessionId===window.KagentChat.sessionId;
  function eligible(v){
    const d=v.data;
    return v.session===scope.sessionId && Object.hasOwn(labels,v.kind) && v.digest &&
      d && !d.damaged && !d.hidden && !d.pending && !d.validation_warning && !d.binding_unverified &&
      (v.kind!=="analysis" || d.receipt?.status==="succeeded") &&
      (v.kind!=="literature" || d.status==="succeeded") && (v.kind!=="workflow" || !d.omitted_steps);
  }
  function stale(){
    clear();notice.textContent=tr("课题、版本或会话已变化，请重新读取。","Study, revision or session changed. Reload.");
  }
  async function load(reset){
    if(reset){
      clear();
      scope={projectPath:history.state?.project?.path,sessionId:window.KagentChat.sessionId};
      if(!scope.projectPath || !Number.isSafeInteger(scope.sessionId)){
        notice.textContent=tr("请先打开项目并选择会话。","Open a project and select a session.");return;
      }
    }
    const token=++generation;
    box.disabled=true;
    try{
      const page=await invoke("study_archive",{...scope,before:reset?null:before});
      if(token!==generation)return;
      if(!current()||(!reset&&(study!==page.active||revision!==page.revision)))return stale();
      study=page.active;revision=page.revision;before=page.versions.at(-1)?.id;
      more.hidden=!page.more || !before;
      for(const v of page.versions.filter(eligible)){
        if(records.has(v.id))continue;
        const name=labels[v.kind][0]+" #"+v.id;
        const refs=Array.isArray(v.data.evidence)?v.data.evidence.filter(ref=>ref?.digest).map(({version,digest})=>({version,digest})):[];
        const node={id:v.id,digest:v.digest,kind:v.kind,name,refs};
        records.set(v.id,node);
        const label=make("label"),toggle=make("input");
        toggle.type="checkbox";toggle.dataset.version=v.id;
        const hint=v.kind==="analysis"?v.data.recipe?.name:v.data.summary||v.data.question;
        label.append(toggle,document.createTextNode(name+" · "+v.created+" "+String(hint||"").slice(0,96)));
        choices.append(label);
        toggle.onchange=()=>{
          if(toggle.checked && selected.size===8){toggle.checked=false;notice.textContent=tr("最多八步。","Limit of eight steps.");return;}
          if(toggle.checked){
            const base=labels[v.kind][0];
            let title=base,number=1;
            while([...selected.values()].some(s=>s.title===title))title=base+" "+(++number);
            selected.set(v.id,{...node,title,input:"",method:"",deps:new Set()});
          }
          else selected.delete(v.id);
          notice.textContent="";
          for(const step of selected.values()){
            step.confirmed=false;
            for(const id of step.deps)if(!selected.has(id))step.deps.delete(id);
            for(const ref of step.refs)if(selected.has(ref.version)&&selected.get(ref.version).digest===ref.digest)step.deps.add(ref.version);
          }
          edit();
        };
      }
      notice.textContent=records.size?tr("仅勾选要复用的操作，所选步骤的前置关系需逐项确认。","Select operations and confirm dependencies for each step."):tr("当前页没有可用记录。","No eligible records on this page.");
    }catch(e){if(token===generation)notice.textContent=String(e);}
    finally{if(token===generation)box.disabled=false;}
  }
  const ordered=()=>Array.from(selected.values()).sort((a,b)=>a.id-b.id);
  function edit(){
    editor.replaceChildren();submit.hidden=!selected.size;
    for(const step of ordered()){
      const card=make("fieldset");
      card.dataset.node=step.id;
      card.append(make("legend",step.name));
      function field(id,label,max){
        const row=make("label",label),el=make("input");
        el.name=id;el.type="text";el.value=step[id];el.maxLength=max;
        el.oninput=()=>{step[id]=el.value;};
        row.append(el);card.append(row);
      }
      field("title",tr("步骤名称","Step title"),80);
      field("input",tr("输入或上游输出（必填）","Input or upstream output (required)"),160);
      field("method",tr("方法和参数（无参数时填写“无”）","Method and parameters (or “none”)"),300);
      card.append(make("p",tr("依赖的步骤（不选表示独立）","Prerequisites (none for an independent step)")));
      const confirm=make("input");
      confirm.name="confirmed";confirm.type="checkbox";
      for(const source of ordered().filter(n=>n.id!==step.id)){
        const row=make("label"),dep=make("input");
        dep.type="checkbox";dep.dataset.dep=source.id;dep.checked=step.deps.has(source.id);
        dep.onchange=()=>{
          if(dep.checked)step.deps.add(source.id);else step.deps.delete(source.id);
          step.confirmed=confirm.checked=false;
        };
        row.append(dep,document.createTextNode(source.name));card.append(row);
      }
      confirm.onchange=()=>{step.confirmed=confirm.checked;};
      const row=make("label");row.append(confirm,document.createTextNode(tr("已确认此步的全部依赖","I confirm this step’s dependencies")));
      card.append(row);editor.append(card);
    }
  }
  async function build(){
    if(!current())return stale();
    const nodes=ordered();
    if(!nodes.length || nodes.some(n=>!n.confirmed||!n.input.trim()||!n.method.trim()||!n.title.trim())){
      notice.textContent=tr("请补全步骤名称、输入、方法和参数，并逐步确认依赖。","Complete each step and confirm its dependencies.");return;
    }
    if(nodes.some(n=>/(?:[a-z]:[\\/]|[\\\/]{2}|(?:^|\s)[~/\\]|(?:api[_-]?key|token|password)\s*[=:])/i.test([n.title,n.input,n.method].join(" ")))){
      notice.textContent=tr("请使用通用名称，移除路径、网址和凭据。","Use generic names. Remove paths, URLs and credentials.");return;
    }
    const done=new Set();
    while(done.size<nodes.length){
      const ready=nodes.filter(n=>!done.has(n.id)&&[...n.deps].every(id=>done.has(id)));
      if(!ready.length){notice.textContent=tr("步骤之间存在循环依赖。","Dependencies contain a cycle.");return;}
      ready.forEach(n=>done.add(n.id));
    }
    const token=++generation;
    box.disabled=true;
    try{
      const latest=await invoke("study_archive",{...scope});
      if(token!==generation)return;
      if(!current() || latest.active!==study || latest.revision!==revision)return stale();
      const ids=new Map(nodes.map(n=>[n.id,crypto.randomUUID()]));
      const steps=nodes.map(n=>({id:ids.get(n.id),title:n.title.trim(),
        instructions:[labels[n.kind][1],tr("输入 · ","Inputs · ")+n.input.trim(),tr("方法和参数 · ","Method and parameters · ")+n.method.trim()].join("\n"),
        depends_on:[...n.deps].map(id=>ids.get(id)),specialist_id:null}));
      if(await create({id:crypto.randomUUID(),title:tr("从课题提取的工作流","Workflow from history"),description:"",steps,builtin:false},
        ()=>token===generation&&current())){
        clear();root.open=false;
      }
    }catch(e){if(token===generation)notice.textContent=String(e);}
    finally{if(token===generation)box.disabled=false;}
  }
  clear();
  for(const event of ["kagent:chat-session-changed","kagent:project-opened","kagent:workspace-left"])document.addEventListener(event,clear);
  document.getElementById("workspace-settings").addEventListener("close",clear);
};
