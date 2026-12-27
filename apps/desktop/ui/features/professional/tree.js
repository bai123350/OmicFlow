"use strict";
window.OmicFlowLab.register({
  id:"tree",title:["自动实验树","Experiment tree"],
  mount(root,{projectPath,sessionId,options,invoke,active,tr,signal}){
    function el(tag,text="",cls=""){const e=document.createElement(tag);e.textContent=text;e.className=cls;return e;}
    function group(cls,...children){const e=el("div","",cls);e.append(...children);return e;}
    function button(key,label,click,primary=false){
      const e=el("button",label,primary?"lab-primary":"");
      e.type="button";e.dataset.action=key;e.onclick=click;return e;
    }
    const note=t=>el("p",t,"lab-muted");
    const states={
      review:tr("依据或差异判断需要复核，已停止追加","Evidence or difference needs review, expansion stopped"),
      waiting:tr("等待回执或下一轮检查","Awaiting receipt or next check"),paused:tr("已暂停","Paused"),
      no_gain:tr("初始路线未超过改善阈值","No initial improvement beyond threshold"),
      constraints:tr("没有合格路线，已停止追加。请核对锁定条件和缺失值。","No eligible route. Expansion stopped. Check locked limits and missing values."),
      stalled:tr("连续两次未刷新最佳结果","No new best in two steps"),
      budget:tr("预算已用完","Budget reached"),exhausted:tr("没有新的单参数邻居","No unseen one-factor alternatives"),
      better:tr("改善","Improved"),within:tr("阈值内","Within threshold"),worse:tr("下降","Worse"),
      missing:tr("无主指标","Missing metric"),timed_out:tr("超时","Timed out"),
      failed:tr("失败","Failed"),running:tr("运行中","Running"),queued:tr("排队","Queued")
    };
    const error=el("p","","lab-error"), picker=el("select"),view=group("lab-stack");
    const open=button("branches",tr("新建探索分支","Open branches"),()=>window.OmicFlowLab.open("branches"));
    const reload=button("reload",tr("刷新","Refresh"),()=>load(picker.value));
    const header=group("lab-row",el("h3",tr("按结果选择下一次实验","Plan the next test from results")),open,reload);
    picker.setAttribute("aria-label",tr("初始分支","Initial branches"));
    root.append(group("lab-stack",header,picker,error,view));
    let generation=0,study,timer;
    const call=(command,request)=>invoke(command,{projectPath,sessionId,request});
    async function load(id){
      const n=++generation;
      view.replaceChildren();clearTimeout(timer);
      try{
        const data=await call("research_branches",{action:"read"});
        if(!active()||generation!==n)return;
        error.textContent="";
        study=data.study;
        picker.replaceChildren();
        for(const g of data.groups.filter(g=>g.plan))picker.add(new Option(g.name+" · "+g.created+" · "+g.plan.id,g.plan.id));
        picker.hidden=!picker.length;
        if(!picker.length){view.append(note(tr("请先从同一基线提交两条路线。","Submit two branches from a common baseline first.")));return;}
        if([...picker.options].some(o=>o.value===id))picker.value=id;
        await request();
      }catch(e){if(active()&&generation===n)error.textContent=String(e);}
    }
    async function request(action="read",revision,limit){
      const n=++generation;
      clearTimeout(timer);error.textContent="";view.inert=true;
      try{
        const response=await call("experiment_tree",{id:picker.value,study,revision,action,limit});
        if(active()&&generation===n)render(response);
      }catch(e){if(active()&&generation===n)error.textContent=String(e);}
      finally{if(active()&&generation===n)view.inert=false;}
    }
    let comparisonState={};
    function render({plan,tree,revision,results,score,params,host,script,options:choices,comparison}){
      window.KagentHypothesisResult.disclose({projectPath,sessionId},
        [plan.baseline,...results.filter(item=>item.score!=null).map(item=>item.id)],view);
      const title=el("strong",host+" · "+script+" · "+plan.metric+(plan.minimize?" ↓ ":" ↑ ")+" ± "+plan.threshold);
      const info=note(tr("初始两次运行不计入追加预算。仅从超过基线改善阈值的当前最佳结果出发，按登记顺序改动一个参数，跳过已试组合。无改善起点、连续两次未刷新最佳结果、无新组合或预算用完时停止。",
        "The original two runs are excluded. Change one registered factor from the best improved result, skipping tried settings. Stop without initial gain, after two steps without a new best, or at exhaustion or budget."));
      const limits=el("details");
      for(const text of window.OmicFlowPareto.describe(plan,tr))info.append(note(text));
      limits.append(el("summary",tr("允许探索的参数范围","Allowed parameters")));
      for(const [k,values] of Object.entries(choices))limits.append(note(k+" · "+values.join(" / ")));
      const rows=group("tree-rows",el("strong",tr("基线","Baseline")+" · "+plan.baseline+" · "+score));
      const index=new Map([[plan.baseline,{name:tr("基线","Baseline"),params,level:0}]]);
      results.forEach((item,i)=>{
        const node=tree?.nodes[i-2], parent=index.get(node?.parent||plan.baseline);
        const name=i<2?"AB"[i]:"#"+(i-1);
        const changes=Object.keys(item.params).filter(k=>item.params[k]!==parent.params[k])
          .map(k=>k+" "+parent.params[k]+" → "+item.params[k]).join(" · ");
        const line=group("tree-node",el("strong",parent.name+" → "+name+" · "+states[item.verdict]+
          (item.score==null?"":" · "+item.score+" (Δ "+(item.delta??tr("超出范围","out of range"))+")")),el("div",changes),note(item.id));
        line.style.marginInlineStart=Math.min(parent.level,6)*12+"px";
        if(item.error)line.append(el("p",item.error,"lab-error"));
        for(const text of window.OmicFlowPareto.problems(item,plan,tr))line.append(el("p",text,"lab-error"));
        rows.append(line);index.set(item.id,{name,level:parent.level+1,params:item.params});
      });
      const controls=group("lab-panel lab-stack");
      if(!tree){
        const count=el("input");Object.assign(count,{name:"limit",type:"number",min:1,max:12,step:1,value:2,required:true});
        const label=el("label",tr("最多追加几次（1–12）","Additional runs (1–12)"));label.append(count);
        const budget=el("strong");
        count.oninput=()=>{budget.textContent=count.validity.valid?tr("追加脚本总时限 ","Extra script budget ")+count.valueAsNumber*plan.seconds+" s":"";};
        count.oninput();
        controls.append(label,budget,button("enable",tr("授权自动推进","Authorize automatic runs"),()=>{
          if(count.reportValidity()&&window.confirm(host+" · "+script+"\n"+count.value+" × "+plan.seconds+" s\n"+
            tr("确认在已登记参数范围内自动提交远端运行？重启应用后可继续。","Authorize remote runs within the registered ranges, including after restart?")))
            request("enable",revision,count.valueAsNumber);
        },true));
      }else{
        controls.append(el("strong",states[tree.state]+" · "+tree.nodes.length+" / "+tree.limit+
          " · "+tree.nodes.length*plan.seconds+" / "+tree.limit*plan.seconds+" s"));
        if(tree.state==="waiting"){
          controls.append(button("pause",tr("暂停追加","Pause expansion"),()=>request("pause",revision)));
          timer=setTimeout(()=>request(),12000);
        }else if(tree.state==="paused"){
          controls.append(button("resume",tr("恢复追加","Resume expansion"),()=>{
            if(window.confirm(tr("继续按原预算自动提交远端实验？","Resume remote runs under the original budget?")))request("resume",revision);
          }));
        }
      }
      if(comparisonState.id!==plan.id)comparisonState={id:plan.id};
      if(comparison)rows.append(window.OmicFlowPareto.panel({plan,results,comparison,base:score},tr,comparisonState));
      view.replaceChildren(title,rows,info,limits,
        note(tr("桌面程序运行且对应会话和课题处于选中状态时自动追加。请保持原主机在线。暂停追加不撤销已排队的远端动作。探索结果需另行验证。",
          "Keep the app open, session and study selected, and host connected. Pausing does not cancel queued work. Validate exploratory findings separately.")),controls);
    }
    signal.addEventListener("abort",()=>clearTimeout(timer));
    document.addEventListener("kagent:study-changed",()=>load(),{signal});
    picker.onchange=()=>request();
    return load(options?.id);
  }
});
