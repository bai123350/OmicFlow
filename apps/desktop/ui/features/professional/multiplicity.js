"use strict";

window.OmicFlowLab.register({
  id:"multiplicity",title:["多重检验","Multiple testing"],
  async mount(root,{tr,active,invoke,projectPath,sessionId}){
    root.classList.add("lab-stack");
    function el(tag,text="",cls=""){
      const e=document.createElement(tag);e.textContent=text;e.className=cls;return e;
    }
    function btn(parent,action,label,click){
      const button=el("button",label);
      button.type="button";button.dataset.action=action;button.onclick=click;
      parent.append(button);return button;
    }
    function field(parent,name,label,type="text"){
      const wrapper=el("label",label);
      const input=el(type==="select"?"select":"input");
      input.name=name;
      if(type!=="select")input.type=type;
      if(type==="text")input.maxLength=256;
      wrapper.append(input);parent.append(wrapper);return input;
    }
    const error=el("p","","lab-error");
    error.setAttribute("role","status");
    const procedures={
      bh:tr("Benjamini–Hochberg · 控制错误发现率 FDR","Benjamini–Hochberg · control FDR"),
      holm:tr("Holm · 控制族错误率 FWER","Holm · control FWER")
    };
    const requirements={
      bh:tr("要求各检验的 p 值有效，且相互独立或满足相应正依赖条件（PRDS）。",
        "Requires valid p-values and independence or the relevant positive dependence condition (PRDS)."),
      holm:tr("要求各检验的 p 值有效，允许任意依赖关系。","Requires valid p-values. Arbitrary dependence is allowed.")
    };
    const columns=[
      ["id",tr("编号","ID")],["hypothesis",tr("原假设及备择方向","Null hypothesis and alternative direction")],
      ["unit",tr("观测单位","Observational unit")],["method",tr("检验方法","Test method")],
      ["assumptions",tr("适用前提","Assumptions")]
    ];
    let busy=false;
    async function send(request){
      if(busy)return;
      busy=true;error.textContent="";
      const controls=root.querySelectorAll("button,input,select");
      for(const control of controls)control.disabled=true;
      try{
        const view=await invoke("research_multiplicity",{projectPath,sessionId,request});
        if(!active())return;
        if(view.missing){
          error.textContent=tr("整组不完整，未计算或保存。应有 ","Incomplete family. No calculation or save. Expected ")+
            view.total+tr(" 项，缺少 ",", missing ")+view.missing.join(", ");
          error.scrollIntoView({block:"nearest"});
          return;
        }
        render(view);
      }catch(e){
        if(active()){error.textContent=String(e);error.scrollIntoView({block:"nearest"});}
      }finally{
        busy=false;
        for(const control of controls)control.disabled=false;
      }
    }
    function registration(study,open){
      const panel=el("details","","lab-panel"),body=el("div","","lab-stack");
      panel.open=open;
      panel.append(el("summary",tr("预先登记检验组","Declare a test family")),body);
      const name=field(body,"name",tr("组名，锁定后不能改写","Family name. Immutable after locking."));
      const procedure=field(body,"procedure",tr("校正方法与目标","Adjustment and target"),"select");
      const note=el("p","","lab-muted");
      for(const [key,label] of Object.entries(procedures))procedure.add(new Option(label,key));
      procedure.onchange=()=>note.textContent=requirements[procedure.value];
      procedure.onchange();body.append(note);
      const alpha=field(body,"alpha",tr("错误率阈值 α","Error-rate threshold α"),"number");
      alpha.min="0";alpha.max="1";alpha.step="any";alpha.value="0.05";
      const dependence=field(body,"dependence",tr("检验间依赖关系及判断依据","Dependence among tests and rationale"));
      const tests=el("div","","lab-stack");body.append(tests);
      function add(){
        if(tests.children.length>=100)return;
        const row=el("div","","lab-panel lab-stack");
        for(const [key,label] of columns)field(row,key,label);
        btn(row,"remove",tr("移除此项","Remove test"),()=>row.remove());
        tests.append(row);
      }
      add();add();
      btn(body,"add",tr("增加检验","Add test"),add);
      btn(body,"lock",tr("锁定清单（2–100 项）","Lock family (2–100 tests)"),()=>{
        const items=[...tests.children].map(row=>Object.fromEntries([...row.querySelectorAll("input")].map(e=>[e.name,e.value.trim()])));
        if(!(alpha.valueAsNumber>0&&alpha.valueAsNumber<1)){
          error.textContent=tr("阈值应在 0 与 1 之间。","Threshold must be between 0 and 1.");return;
        }
        return send({action:"lock",study,family:{name:name.value.trim(),procedure:procedure.value,alpha:alpha.valueAsNumber,
          dependence:dependence.value.trim(),tests:items}});
      }).className="lab-primary";
      return panel;
    }
    function locked(study,group){
      const {plan,digest,result}=group;
      const panel=el("div","","lab-panel lab-stack");
      panel.append(el("h4",plan.name+" · "+plan.tests.length+" · "+procedures[plan.procedure]+" · α = "+plan.alpha),
        el("p",tr("锁定时间 ","Locked ")+group.locked+" UTC · SHA-256 "+digest,"lab-muted"),
        el("p",requirements[plan.procedure]+" "+plan.dependence));
      const fields=[];
      if(result)panel.append(el("p",tr("已校正 ","Evaluated ")+group.evaluated+" UTC"));
      for(const test of plan.tests){
        const row=el("div","","lab-panel lab-stack");
        row.append(el("strong",test.id+" · "+test.hypothesis),el("p",columns.slice(2).map(([key,label])=>label+" "+test[key]).join(" · ")));
        if(result){
          const item=result.rows.find(item=>item.id===test.id);
          row.append(el("p","p = "+item.p+" · "+tr("调整后 ","adjusted ")+item.adjusted+
            " · "+(item.meets?tr("达到阈值","Meets threshold"):tr("未达到阈值","Below evidence threshold"))),
            el("p",tr("原始出处 ","Source ")+item.source,"lab-muted"));
        }else{
          fields.push({id:test.id,p:field(row,"p",tr("原始 p 值","Raw p-value")),source:field(row,"source",tr("出处和版本","Source and version"))});
        }
        panel.append(row);
      }
      if(!result){
        const confirmed=field(panel,"confirmed",tr("已核对每项原始检验和来源，确认适用条件成立","I verified the tests, sources and assumptions."),"checkbox");
        panel.addEventListener("input",e=>{if(e.target!==confirmed)confirmed.checked=false;error.textContent="";});
        btn(panel,"evaluate",tr("核对并保存整组结果（仅一次）","Check and save complete results once"),()=>{
          const evidence=fields.map(item=>({id:item.id,p:item.p.value.trim(),source:item.source.value.trim()}));
          return send({action:"evaluate",digest,study,evidence,confirmed:confirmed.checked});
        }).className="lab-primary";
      }
      return panel;
    }
    function render({study,families}){
      root.replaceChildren(el("h3",tr("先固定检验范围，再录入原始 p 值","Lock the family before entering raw p-values")),
        el("p",tr("锁定时间仅记录本机登记。原始检验、适用性和是否提前查看过结果由研究者复核。缺项不缩小分母，未提交的输入不会保存。",
          "Timestamps record local registration only. Verify tests, assumptions and prior exposure yourself. Missing tests never reduce the family. Unsaved edits are not retained."),"lab-muted"),error);
      if(!study){root.append(el("p",tr("请先在科研记录中选择课题。","Select a study first.")));return;}
      root.append(el("p",tr("当前课题 #","Study #")+study),registration(study,!families.length));
      for(const family of families)root.append(locked(study,family));
    }
    root.append(error);
    await send({action:"read"});
  }
});
