"use strict";

window.OmicFlowLab.register({
  id:"branches",title:["探索分支","Branches"],
  mount(root,ctx){
    const {tr,active,projectPath,sessionId}=ctx;
    function el(tag,text="",cls=""){
      const e=document.createElement(tag);
      e.className=cls;e.textContent=text;return e;
    }
    const group=(cls,...children)=>{const e=el("div","",cls); e.append(...children); return e;};
    const note=t=>el("p",t,"lab-muted");
    const row=(...children)=>group("lab-row",...children);
    function btn(key,label,click,primary=false){
      const b=el("button",label,primary?"lab-primary":"");
      b.type="button"; b.dataset.action=key; b.onclick=click; return b;
    }
    function field(label,e){const l=el("label",label);l.append(e);return l;}
    function select(name,options){
      const s=el("select");s.name=name;
      for(const [v,t] of options)s.add(new Option(t,v));
      return s;
    }
    function num(name,min,max,value,step=1){
      const input=el("input");Object.assign(input,{name,type:"number",required:true,min,max,value,step});return input;
    }
    const status=el("p","","lab-error"), form=group("lab-stack"),history=group("lab-stack");
    status.setAttribute("role","status");
    root.className+=" lab-stack";
    const reload=btn("reload",tr("刷新结果","Refresh"),()=>load(true));
    root.append(row(el("h3",tr("从同一基线比较两条路线","Compare two branches from one baseline")),reload),status,form,history);
    let busy=false;
    async function send(request,then){
      if(busy||!active()) return;
      busy=true;status.textContent="";form.inert=reload.disabled=true;
      try {
        const result=await ctx.invoke("research_branches",{projectPath,sessionId,request});
        if(active())then(result);
      }catch(e){if(active())status.textContent=String(e);}
      finally{busy=false;form.inert=reload.disabled=false;}
    }
    const labels={
      queued:tr("排队中","Queued"),running:tr("运行中","Running"),failed:tr("失败","Failed"),
      timed_out:tr("已超时","Timed out"),missing:tr("缺少主指标","Missing metric"),
      within:tr("差异未超过阈值","Within threshold"),better:tr("改善","Improved"),worse:tr("下降","Worse")
    };
    const diff=(a,b)=>Object.keys(b).filter(k=>a[k]!==b[k]).map(k=>k+"  "+a[k]+" → "+b[k]).join(" · ");
    function results(data){
      history.replaceChildren(el("h3",tr("比较记录","Comparisons")));
      const shown=[];
      if(!data.groups.length)history.append(note(tr("还没有提交的分支。","No submitted comparisons yet.")));
      for(const g of data.groups){
        if(g.unavailable){history.append(note(g.id+tr(" · 记录待核对"," · Record unavailable")));continue;}
        const p=g.plan;
        shown.push(p.baseline,...g.results.filter(r=>r.state==="succeeded").map(r=>r.id));
        const block=group("lab-panel lab-stack",el("strong",g.name+" · "+g.created+" UTC"),
          note(tr("基线 ","Baseline ")+p.baseline+" · "+p.metric+" = "+g.base+(p.minimize?" ↓ ":" ↑ ")+" · ±"+p.threshold+" · "+p.seconds*2+" s"));
        for(const text of window.OmicFlowPareto.describe(p,tr))block.append(note(text));
        const grid=group("branch-grid");
        g.results.forEach((r,i)=>{
          const result=labels[r.verdict]||r.state;
          const title=(i?"B":"A")+" · "+result+(r.score==null?"":" · "+r.score+" (Δ "+(r.delta??tr("超出范围","out of range"))+")");
          const box=group("lab-stack",el("strong",title),el("div",diff(g.params,r.params)),note(r.id));
          if(r.state==="succeeded")box.append(note(Object.entries(r.metrics).map(([k,v])=>k+" = "+v).join(" · ")));
          if(r.error) box.append(el("p",r.error,"lab-error"));
          for(const text of window.OmicFlowPareto.problems(r,p,tr))box.append(el("p",text,"lab-error"));
          grid.append(box);
        });
        block.append(grid);
        if(g.comparison) block.append(window.OmicFlowPareto.panel(g,tr));
        if(window.OmicFlowLab.has("tree"))block.append(row(btn("tree",tr("查看自动实验树","Open experiment tree"),()=>window.OmicFlowLab.open("tree",{id:p.id}))));
        history.append(block);
      }
      window.KagentHypothesisResult.disclose({projectPath,sessionId},shown,history);
    }
    function selectionRules(b,metric,reset){
      const panel=el("details","","lab-panel");
      panel.append(el("summary",tr("锁定自动追加条件与自定义比率","Lock expansion limits and custom rate")),
        note(tr("提交后条件不可更改。只从满足所有上下限且有改善的路线追加，缺失值不视为零。时限不能代替实测值。",
          "Rules cannot change after submission. Expand only improved runs meeting every limit. A missing value is not zero. Use actual measurements.")));
      const fields=Object.keys(b.metrics).map((key,i)=>{
        const lower=num("min-"+i,"","","","any"),upper=num("max-"+i,"","","","any");
        lower.required=upper.required=false;
        panel.append(row(el("strong",key+" · "+b.metrics[key]),field(tr("下限","Min"),lower),field(tr("上限","Max"),upper)));
        return {key,lower,upper};
      });
      const custom=el("input");custom.type="checkbox";custom.name="custom-rate";
      const name=el("input");Object.assign(name,{name:"rate-name",value:tr("完成率","Completion rate"),required:true,maxLength:80});
      const aggregation=select("aggregation",[["macro",tr("分组等权","Equal groups")],["pooled",tr("合并计数","Pooled counts")]]);
      const rows=group("lab-stack"),groups=[];
      const add=btn("add-group",tr("添加分组","Add group"),()=>{appendGroup();reset();});
      const body=group("lab-stack",row(field(tr("比率名","Rate name"),name),field(tr("汇总方式","Aggregation"),aggregation)),
        note(tr("每组选择不同的整数计数列，零分母或缺项会阻止选优。比率以 0–1 表示，差异阈值同单位。",
          "Select distinct integer counts. Missing counts or zero denominators block selection. Use fractions (0–1) for the rate and threshold.")),rows,row(add));
      function appendGroup(){
        const index=groups.length;
        const label=el("input");Object.assign(label,{name:"group-name",value:tr("分组","Group ")+(index+1),required:true,maxLength:80});
        const options=fields.map(({key})=>[key,key+" = "+b.metrics[key]]);
        const n=select("numerator",options),d=select("denominator",options);
        n.selectedIndex=2*index;d.selectedIndex=2*index+1;
        const part={label,n,d};
        const remove=btn("remove-group",tr("移除","Remove"),()=>{
          line.remove();groups.splice(groups.indexOf(part),1);add.disabled=false;reset();
        });
        const line=row(field(tr("分组","Group"),label),field(tr("分子","Numerator"),n),field(tr("分母","Denominator"),d));
        if(index)line.append(remove);
        rows.append(line);groups.push(part);
        add.disabled=groups.length>=16 || fields.length<2*groups.length+2;
      }
      if(fields.length>=2){
        const toggle=el("label");
        toggle.append(custom,el("span",tr("以自定义比率为主指标","Use custom rate as the primary metric")));
        custom.onchange=()=>{metric.disabled=custom.checked;body.hidden=!custom.checked;};
        body.hidden=true;appendGroup();panel.append(toggle,body);
      }
      function read(plan){
        const limits=[];
        for(const {key,lower,upper} of fields){
          if(!lower.validity.valid||!upper.validity.valid){
            panel.open=true;(lower.validity.valid?upper:lower).reportValidity();return false;
          }
          if(lower.value||upper.value)limits.push({metric:key,min:lower.value?lower.valueAsNumber:null,max:upper.value?upper.valueAsNumber:null});
        }
        if(limits.length)plan.limits=limits;
        if(custom.checked){
          if(!name.value.trim()||groups.some(g=>!g.label.value.trim())){
            panel.open=true;status.textContent=tr("请填写比率与分组名称。","Name the rate and groups.");return false;
          }
          plan.metric=name.value.trim();
          plan.rate={aggregation:aggregation.value,missing:"reject",groups:groups.map(g=>({name:g.label.value.trim(),numerator:g.n.value,denominator:g.d.value}))};
        }
        return true;
      }
      return {panel,read};
    }
    function setup({study,baselines}){
      form.replaceChildren();
      if(!baselines.length){
        form.append(note(tr("在当前课题内先完成一次有指标的登记实验。请保留原配方，并登记至少两种不同于基线的参数组合。",
          "Complete a measured run in this study with its original recipe and at least two alternative settings.")));return;
      }
      const pick=select("baseline",baselines.map(b=>[b.id,b.name+" · "+b.host+" · "+b.id]));
      const editor=group("lab-stack");
      form.append(field(tr("成功基线","Successful baseline"),pick),editor);
      function configure(){
        const b=baselines[pick.selectedIndex];
        window.KagentHypothesisResult.disclose({projectPath,sessionId},[b.id],editor);
        const metrics=select("metric",Object.entries(b.metrics).map(([k,v])=>[k,k+" = "+v]));
        const goal=select("goal",[[0,tr("越高越好","Maximize")],[1,tr("越低越好","Minimize")]]);
        const threshold=num("threshold",0,"",0,"any"),seconds=num("seconds",1,b.max,b.seconds);
        const inputs=[], columns=group("branch-grid");
        b.variants.forEach((set,i)=>{
          const box=group("lab-stack lab-panel",el("strong",i?tr("路线 B","Branch B"):tr("路线 A","Branch A")));
          const fields=[];
          for(const [k,values] of Object.entries(b.choices)){
            const s=select(i+"-"+k,values.map(v=>[v,v]));s.value=set[k];
            fields.push([k,s]);box.append(field(k+" · "+tr("基线 ","Baseline ")+b.params[k],s));
          }
          inputs.push(fields);columns.append(box);
        });
        const preview=group("lab-stack");
        const rules=selectionRules(b,metrics,()=>preview.replaceChildren());
        function check(){
          if(!seconds.reportValidity()||!threshold.reportValidity())return;
          const plan={id:crypto.randomUUID(),study,baseline:b.id,metric:metrics.value,minimize:goal.value==="1",
            threshold:threshold.valueAsNumber,seconds:seconds.valueAsNumber,
            variants:inputs.map(set=>Object.fromEntries(set.map(([k,s])=>[k,s.value])))};
          if(!rules.read(plan))return;
          send({action:"compare",plan},({preview:p})=>{
            const display=group("lab-panel lab-stack",el("strong",p.host+" · "+p.script+" · "+p.input),
              note("SHA-256 · "+p.sha+" / "+p.input_sha),
              note(p.locked?tr("环境已锁定","Locked environment"):tr("环境未锁定，请核对环境差异。","Environment unlocked. Review differences.")));
            p.plan.variants.forEach((v,i)=>display.append(el("p",(i?"B":"A")+" · "+diff(b.params,v))));
            for(const text of window.OmicFlowPareto.describe(p.plan,tr))display.append(el("strong",text));
            display.append(el("p",p.plan.metric+(p.plan.minimize?" ↓ ":" ↑ ")+p.score+" ± "+p.plan.threshold),
              note(tr("按相对基线的绝对变化量判定改善或下降，阈值内保留为无明显差异。多参数变动不能分离单项影响。",
                "Differences within the threshold are retained as ties. Joint changes cannot isolate individual effects.")),
              el("strong",tr("独立运行 2 次，脚本总时限 ","Two runs, combined script limit ")+p.budget+" s"),
              row(btn("submit",tr("确认在节点提交两条路线","Submit both on host"),()=>send({action:"compare",plan:p.plan,approval:p.approval},show),true)));
            preview.replaceChildren(display);
          });
        }
        editor.oninput=editor.onchange=()=>preview.replaceChildren();
        editor.replaceChildren(row(field(tr("主指标","Metric"),metrics),field(tr("方向","Direction"),goal),
          field(tr("差异阈值","Threshold"),threshold),field(tr("每次时限（秒）","Seconds per run"),seconds)),
          rules.panel,columns,row(btn("preview",tr("预览差异与预算","Preview changes and budget"),check,true)),preview);
      }
      pick.onchange=configure;configure();
    }
    function show(data){setup(data);results(data);}
    function load(preserve){return send({action:"read"},data=>{
      if(!preserve||form.dataset.study!==String(data.study))show(data);else results(data);
      form.dataset.study=String(data.study);
    });}
    document.addEventListener("kagent:study-changed",()=>load(false),{signal:ctx.signal});
    return load(false);
  }
});
