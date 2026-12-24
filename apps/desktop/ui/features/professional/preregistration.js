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
    const create=panel(), history=el("div","","lab-stack");
    root.classList.add("lab-stack");
    root.append(note(tr("先锁定方案，再单独授权远端运行。每次登记保留原件，不能追认已完成的实验。",
      "Lock a plan before authorizing a remote run. Plans are permanent and cannot be attached to past runs.")),
      create, error, history);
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
    async function register(body) {
      await invoke("register_research_protocol",{...scope,body});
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
      if (p.kind==="initial" && item.input_sha256) {
        const compare=(kind,input)=>register({...p,kind,input,baseline_id:requestId});
        a.append(button(tr("登记同输入复算","Register repeat"),"repeat",()=>compare("repeat",p.input)));
        const alternatives=Object.keys(p.recipe.inputs).filter(name=>name!==p.input);
        if (alternatives.length) {
          const alternative=select(a,tr("另选输入","Other input"),alternatives);
          a.append(button(tr("登记独立验证","Register validation"),"independent",()=>compare("independent",alternative.value)));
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
