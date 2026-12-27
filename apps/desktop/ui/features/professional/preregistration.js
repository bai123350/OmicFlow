"use strict";

window.OmicFlowLab.register({
  id:"preregistration",
  title:["方案预登记","Preregistration"],
  mount(root,ctx) {
    const {tr,invoke,active,projectPath,sessionId}=ctx;
    const scope={projectPath,sessionId};
    const el=(tag,text="",className="")=>Object.assign(document.createElement(tag),{textContent:text,className});
    const note=text=>el("p",text,"lab-muted");
    const row=()=>el("div","","lab-row");
    const panel=()=>el("article","","lab-panel lab-stack");
    const error=el("p","","lab-error");
    error.role="alert";
    const create=panel(), history=el("div","","lab-stack"), usages=panel();
    root.classList.add("lab-stack");
    root.append(note(tr("先锁定方案，再单独授权远端运行。每次登记保留原件，不能追认已完成的实验。",
      "Lock a plan before authorizing a remote run. Plans are permanent and cannot be attached to past runs.")),
      create, usages, error, history);
    let busy=false;
    async function handle(fn) {
      if (busy || !active()) return;
      busy=true;
      error.textContent="";
      try {
        const task=fn();
        root.inert=Boolean(task);
        await task;
      }
      catch (e) {
        if (active()) {
          error.textContent=String(e);
          error.scrollIntoView({block:"nearest"});
        }
      } finally {
        root.inert=false;
        busy=false;
      }
    }
    function button(text,action,fn,primary=false) {
      const b=el("button",text,primary?"lab-primary":"");
      b.type="button";
      b.dataset.action=action;
      b.onclick=()=>handle(fn);
      return b;
    }
    function field(parent,text,control) {
      const label=el("label",text);
      label.append(control);
      parent.append(label);
      return control;
    }
    function select(parent,text,options) {
      const menu=el("select");
      for (const opt of options) {
        const [value,label]=Array.isArray(opt)?opt:[opt,opt];
        menu.add(new Option(label,value));
      }
      return field(parent,text,menu);
    }
    function input(parent,text,name,type="text") {
      const box=Object.assign(el("input"),{name,type,required:true});
      if (type==="number") box.step="any";
      return field(parent,text,box);
    }
    const purposes={analysis:tr("分析","Analysis"),train:tr("训练","Training"),tune:tr("调参","Tuning"),
      validation:tr("验证","Validation"),test:tr("测试","Testing")};
    const overlap=request=>invoke("research_sample_overlap",{...scope,request});
    function sampleForm(parent,recipe,validation=false) {
      const fields=row();
      const choices=[["primary",tr("主输入","Primary input")]];
      if(recipe.companions?.samples) choices.push(["samples",tr("样本附表","Sample companion")]);
      const source=select(fields,tr("清单来源","Roster source"),choices);
      const file=input(fields,tr("选择与运行输入完全相同的本地文件","Select an exact local copy"),"roster","file");
      file.accept=".csv,.tsv";
      const column=input(fields,tr("个体标识列","Subject ID column"),"subject-column");
      column.value="subject_id";
      const namespace=input(fields,tr("命名空间（留空按未知处理）","Namespace (blank means unknown)"),"namespace");
      namespace.required=false;
      const version=input(fields,tr("数据版本","Dataset version"),"data-version");
      const purpose=select(fields,tr("用途","Purpose"),Object.entries(purposes));
      if(validation) purpose.value="validation";
      parent.append(note(tr("仅限 4 MiB 内的 UTF-8 CSV/TSV。仅在本机解析，登记后在本会话保存带随机盐的标识摘要。仅在同一命名空间内比较。不要将个体信息填入版本或命名空间。",
        "UTF-8 CSV/TSV up to 4 MiB. Processing stays local. Registration saves salted ID hashes in this chat. Only matching namespaces are compared. Keep IDs out of labels.")),fields);
      return async optional=>{
        const selected=file.files[0];
        if (!selected&&optional) return null;
        for(const box of [file,column,version]) if(!box.reportValidity()) throw Error(tr("请选择文件并填写标识列和版本。","Choose a file, ID column and version."));
        if(selected.size>4*1024*1024) throw Error(tr("本地清单超过 4 MiB。","Roster exceeds 4 MiB."));
        const labels={column:column.value.trim(),namespace:namespace.value.trim(),version:version.value.trim(),purpose:purpose.value,source:source.value};
        const content=new TextDecoder("utf-8",{fatal:true,ignoreBOM:true}).decode(await selected.arrayBuffer());
        return {labels,content};
      };
    }
    function showReport(target,report) {
      target.dataset.sampleReport="true";
      const describe=usage=>{
        const m=usage.manifest;
        const text=[usage.input,usage.run_id];
        if(m) text.push(purposes[m.labels.purpose],m.labels.version,m.labels.namespace||tr("无命名空间","No namespace"),
          m.subjects==null?tr("标识不完整","Incomplete IDs"):tr(`${m.subjects} 个个体`,`${m.subjects} subjects`),m.labels.column,m.labels.source,
          tr("清单 SHA-256 ","Roster SHA-256 ")+m.sha256);
        else text.push(tr("缺少对应输入的样本记录","No matching roster"));
        if(usage.input_sha256&&usage.input_sha256!==m?.sha256) text.push(tr("输入 SHA-256 ","Input SHA-256 ")+usage.input_sha256);
        for(const ref of usage.references) text.push(tr("稿件 ","Manuscript ")+ref);
        return note(text.filter(Boolean).join(" · "));
      };
      target.replaceChildren(el("strong",tr(`运行对照 · 重叠 ${report.overlap} · 已核对无交集 ${report.disjoint} · 未知 ${report.unknown}`,
        `Runs · Overlap ${report.overlap} · Checked disjoint ${report.disjoint} · Unknown ${report.unknown}`)),describe(report.dataset));
      if(!report.dataset.input_sha256) target.append(note(tr("预览使用本地副本。运行结束后须再次核对远端输入摘要。",
        "Preview uses a local copy. Recheck the measured digest after the run.")));
      if(!report.manuscript_available) target.append(note(tr("当前稿件引用不可核验。","Current manuscript references unavailable.")));
      for(const pair of report.comparisons){
        const label=pair.baseline?tr("首跑 · ","Initial · "):"";
        const count=pair.overlap===null?tr("未知","Unknown"):tr(`重叠 ${pair.overlap} 个个体`,`${pair.overlap} shared subjects`);
        target.append(el("p",label+count),describe(pair.dataset));
      }
      target.append(note(tr("仅比较已登记用途且可核验的成功运行及指定首跑。标识缺失或命名空间不同按未知计。无交集时仍需核对重复测量、同一实体多种标识及其他相关性。",
        "Checks cover the initial run and registered successful runs. Missing IDs or different namespaces are unknown. Even with zero overlap, verify repeated measures, alternate IDs and other dependencies.")));
    }
    async function selectRun() {
      const runs=(await invoke("registered_experiment_runs",scope)).filter(run=>run.project===projectPath&&
        run.session_id===sessionId&&run.receipt?.status==="succeeded");
      if(!active()) return;
      const body=el("div","","lab-stack");
      usages.querySelector(".lab-stack")?.remove();
      usages.append(body);
      if(!runs.length){body.append(note(tr("当前会话尚无成功运行。","No successful runs in this chat.")));return;}
      const server=select(body,tr("历史运行","Run"),runs.map(run=>[run.run_id,[run.recipe.name,run.input,run.run_id].join(" · ")]));
      const area=el("div","","lab-stack");
      body.append(area);
      server.onchange=()=>{
        const run=runs[server.selectedIndex];
        const result=el("div","","lab-stack");
        area.replaceChildren();
        const data=sampleForm(area,run.recipe);
        const actions=row();
        actions.append(button(tr("登记或更新用途与样本","Record or update dataset"),"record-roster",async()=>{
          const declaration=await data(false);
          if(!active()) return;
          const report=await overlap({action:"record",run_id:run.run_id,declaration});
          if(!active()) return;
          for(const view of root.querySelectorAll("[data-sample-report]")) {
            if(view.childElementCount) view.replaceChildren(note(tr("样本登记有更新，请重新核对。","A dataset changed. Please recheck.")));
          }
          showReport(result,report);
        }),button(tr("读取已登记对照","Read comparisons"),"read-roster",async()=>{
          const report=await overlap({action:"read",run_id:run.run_id});
          if(active()) showReport(result,report);
        }));
        area.oninput=()=>result.replaceChildren();
        area.append(actions,result);
      };
      server.onchange();
    }
    usages.append(el("h3",tr("跨实验样本与用途","Samples and dataset purposes")),
      note(tr("先为首跑、训练和调参运行登记数据用途，再预览验证输入。更正用途会重新计算对照，原始运行回执保持不变。",
        "Register the initial, training and tuning runs before checking a validation input. Updating a declaration recalculates comparisons and preserves receipts.")),
      button(tr("选择成功运行","Select successful run"),"choose-roster",selectRun));
    async function register(body,samples=null) {
      if(!active()) return;
      await invoke("register_research_protocol",{...scope,body,samples});
      if (active()) await load();
      if (active()) history.scrollIntoView({block:"start"});
    }
    function editor(recipes) {
      create.replaceChildren(el("h3",tr("登记新方案","Register a plan")));
      if (!recipes.length) {
        create.append(note(tr("请先到实验面板登记带数值指标的实验。","Register an experiment with numeric metrics in Experiments first.")));
        return;
      }
      const title=input(create,tr("研究题目","Research question"),"title");
      const controls=input(create,tr("对照组与控制条件","Comparison group and controls"),"controls");
      const settings=row(), choices=row(), script=note("");
      const method=select(settings,tr("已登记实验","Experiment"),recipes.map(r=>r.name));
      let recipe,alias,parameters,timeout;
      function choose() {
        recipe=recipes[method.selectedIndex];
        script.textContent=[recipe.host,recipe.script,"SHA-256",recipe.script_sha256].join(" · ");
        choices.replaceChildren();
        alias=select(choices,tr("输入","Input"),Object.keys(recipe.inputs));
        parameters=Object.entries(recipe.parameters).map(([name,values])=>[name,select(choices,name,values)]);
        timeout=input(choices,tr("时限（秒）","Timeout (s)"),"timeout","number");
        Object.assign(timeout,{min:"1",max:recipe.max_seconds,step:"1",value:recipe.max_seconds});
      }
      method.onchange=choose;
      choose();
      const missing=select(settings,tr("缺失处理","Missing metrics"),[
        ["require_all",tr("任一缺失均不判定","Require all metrics")],
        ["report_secondary",tr("次指标可缺，标记不完整","Allow missing secondary metrics and flag them")],
      ]);
      const list=el("div","","lab-stack");
      const metrics=new Map();
      function addMetric() {
        const line=row();
        line.append(el("strong",metrics.size?tr("次指标","Secondary"):tr("主指标","Primary")));
        const key=input(line,tr("回执字段","Receipt key"),"metric");
        const unit=input(line,tr("单位","Unit"),"unit");
        const target=input(line,tr("目标值","Target"),"target","number");
        const tolerance=input(line,tr("绝对容差 ±","Tolerance ±"),"tolerance","number");
        tolerance.min="0";
        if (metrics.size) line.append(button(tr("移除","Remove"),"remove",()=>{
          metrics.delete(line);
          line.remove();
          add.disabled=false;
        }));
        metrics.set(line,()=>({name:key.value.trim(),unit:unit.value.trim(),target:target.valueAsNumber,tolerance:tolerance.valueAsNumber}));
        list.append(line);
        add.disabled=metrics.size>=16;
      }
      const add=button(tr("添加次指标","Add secondary"),"add",addMetric);
      addMetric();
      const actions=row();
      actions.append(add,button(tr("锁定方案","Lock plan"),"lock",()=>{
        for (const box of create.querySelectorAll("input")) {
          if (!box.reportValidity()) return;
        }
        return register({title:title.value.trim(),controls:controls.value.trim(),missing:missing.value,
          kind:"initial",baseline_id:null,recipe,input:alias.value,timeout_seconds:timeout.valueAsNumber,
          params:Object.fromEntries(parameters.map(([name,field])=>[name,field.value])),
          metrics:Array.from(metrics.values(),read=>read())}).then(()=>{if (active()) editor(recipes);});
      },true));
      create.append(settings,choices,script,list,
        note(tr("成功回执按字段名逐项比较，容差含边界。单位和对照由研究者声明，须核对脚本。输入摘要不同不等于样本独立。",
          "Numeric receipt keys are checked against inclusive bounds. Verify declared units and controls in the script. Different file hashes do not establish sample independence.")),
        actions);
    }
    const kinds={initial:tr("首跑","Initial"),repeat:tr("同输入复算","Repeat"),independent:tr("独立验证候选","Independent validation candidate")};
    const states={
      reserved:tr("已锁定，未提交","Locked, unsent"),pending:tr("等待回执","Pending"),running:tr("运行中","Running"),
      failed:tr("运行失败","Failed"),timed_out:tr("超时","Timed out"),retired:tr("运行已清除","Run cleared"),
      invalid:tr("回执或运行身份无效","Invalid run or receipt"),within:tr("均在容差内","Within tolerance"),
      partial:tr("已有值在容差内，次指标缺失","Available values within tolerance, missing secondary"),
      incomplete:tr("必要指标缺失，无法判定","Missing required metric"),outside:tr("超出容差","Outside tolerance"),
      input_mismatch:tr("输入摘要不符合验证类型","Input hash mismatch"),
      baseline_unavailable:tr("首跑回执不可用","Initial receipt unavailable"),
    };
    function card(item) {
      const {body:p,state,run_id:requestId}=item;
      const c=panel();
      c.dataset.kind=p.kind;
      const info=el("details");
      info.append(el("summary",tr("查看原件和摘要","Original plan and hashes")),
        note("SHA-256 · "+item.digest),note(tr("运行编号 ","Run ID ")+requestId));
      if (p.baseline_id) info.append(note(tr("首跑编号 ","Initial run ID ")+p.baseline_id));
      if (item.input_sha256) info.append(note(tr("输入 SHA-256 ","Input SHA-256 ")+item.input_sha256));
      info.append(el("pre",JSON.stringify(p,null,2)));
      c.append(el("h3",p.title+" · "+kinds[p.kind]+" · "+states[state]),
        note([new Date(item.created*1000).toLocaleString(),p.recipe.host,p.recipe.name,p.input].join(" · ")),
        el("p",tr("对照 ","Controls ")+p.controls+" · "+(p.missing==="require_all"?tr("要求全部指标","Require all"):tr("次指标允许缺失","Optional secondary metrics"))));
      const history=item.exposure;
      if(history){
        c.dataset.exposure=history.classification;
        const names={prospective:tr("锁定前未记录披露","No prior disclosure recorded"),
          unknown:tr("使用史待核","Unknown exposure"),repeat:tr("预登记复算","Registered repeat"),
          exploratory:tr("探索性结果 · 锁定前已披露或用于选优","Exploratory · exposed before lock")};
        c.append(el("strong",names[history.classification]));
        const timeline=el("details");
        timeline.append(el("summary",tr("得分使用史 · 关联运行 ","Score history · related runs ")+history.total),
          note(tr("仅限本会话。展示记录表示得分已返回结果界面，外部使用未知。最多列出 20 条关联。","Session only. Shown means returned to a results view. External use unknown. Up to 20 related runs.")));
        for(const {id,events,prior} of [{id:requestId,events:history.current},...history.related]){
          if(!events)continue;
          timeline.append(el("strong",(prior?"⚠ ":"")+id));
          for(const [key,label] of [["locked",tr("锁定","Locked")],["ready",tr("完成","Completed")],["shown",tr("展示","Shown")],["selected",tr("参与选优","Used for selection")]]){
            if(events[key])timeline.append(note(label+" #"+events[key][0]+" · "+new Date(events[key][1]*1000).toLocaleString()));
          }
          if(events.input)timeline.append(note("SHA-256 · "+events.input));
          if(events.members)timeline.append(note(tr("成员摘要 ","Member digest ")+events.members));
        }
        c.append(timeline);
      }
      p.metrics.forEach((m,i)=>{
        const actual=item.values.length?" · "+tr("实测 ","Observed ")+(item.values[i]??tr("缺失","missing")):"";
        c.append(el("p",[(i?tr("次","Secondary"):tr("主","Primary")),m.name,m.target,"±",m.tolerance,m.unit].join(" ")+actual));
      });
      const a=row();
      c.append(info,a);
      const dispatch=async(start)=>{
        try {
          if (start) await invoke("start_registered_experiment",{...scope,requestId,name:p.recipe.name,
            input:p.input,params:p.params,timeoutSeconds:p.timeout_seconds,baselineId:null,expectedRecipe:p.recipe});
          else await invoke("refresh_registered_experiment",{...scope,requestId});
        } finally { if (active()) await load(); }
      };
      if (state==="reserved") a.append(button(tr("提交远端运行","Start remote run"),"start",()=>dispatch(true),true));
      if (["running","pending"].includes(state)) a.append(button(tr("核对回执","Check receipt"),"refresh",()=>dispatch(false)));
      if (item.input_sha256) {
        const result=el("div","","lab-stack");
        c.append(result);
        a.append(button(tr("核对样本重叠","Check sample overlap"),"samples",async()=>{
          const report=await overlap({action:"read",run_id:requestId});
          if(active()) showReport(result,report);
        }));
      }
      if (p.kind==="initial" && item.input_sha256) {
        const compare=(kind,input)=>register({...p,kind,input,baseline_id:requestId});
        a.append(button(tr("登记同输入复算","Register repeat"),"repeat",()=>compare("repeat",p.input)));
        const alternatives=Object.keys(p.recipe.inputs).filter(name=>name!==p.input);
        if (alternatives.length) {
          const alternative=select(a,tr("另选输入","Other input"),alternatives);
          const preview=el("details"), result=el("div","","lab-stack");
          preview.append(el("summary",tr("登记前核对验证输入（可选）","Check validation input before registration (optional)")));
          const sample=sampleForm(preview,p.recipe,true);
          preview.append(button(tr("预览与首跑及历史运行的重叠","Preview overlap with initial and historical runs"),"preview-overlap",async()=>{
            const declaration=await sample(false);
            if(!active()) return;
            const report=await overlap({action:"preview",baseline_id:requestId,input:alternative.value,declaration});
            if(active()) showReport(result,report);
          }),result);
          alternative.onchange=()=>{
            preview.querySelector('[name="roster"]').value="";
            result.replaceChildren();
          };
          preview.oninput=()=>result.replaceChildren();
          c.append(preview);
          a.append(button(tr("登记独立验证","Register validation"),"independent",async()=>register(
            {...p,kind:"independent",input:alternative.value,baseline_id:requestId},await sample(true))));
        }
      }
      if (!a.childElementCount) a.remove();
      return c;
    }
    async function load(before=null) {
      const items=await invoke("research_protocols",{...scope,before});
      if (!active()) return;
      if (before===null) {
        const heading=row();
        heading.append(el("h3",tr("方案历史","Registered plans")),button(tr("刷新","Refresh"),"reload",()=>load()));
        history.replaceChildren(heading);
      }
      history.querySelector('[data-action="older"]')?.remove();
      history.append(...items.map(card));
      if (items.length===20) history.append(button(tr("更早的方案","Older plans"),"older",()=>load(items.at(-1).sequence)));
    }
    return handle(async()=>{
      await load();
      if (!active()) return;
      const recipes=await invoke("experiment_recipes",{projectPath});
      if (active()) editor(recipes);
    });
  },
});
