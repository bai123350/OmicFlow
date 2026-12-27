"use strict";

// Only compare completed, eligible runs of one approved plan. Exact ties
// remain visible. The primary threshold for scheduling does not apply here.
globalThis.OmicFlowPareto = (() => {
  const bounds = ({metric,min,max}) =>
    (min==null?"":min+" ≤ ")+metric+(max==null?"":" ≤ "+max);

  function describe(plan,tr){
    const lines=[];
    if(plan.limits?.length)lines.push(tr("已锁定的追加条件","Locked expansion rules")+" · "+plan.limits.map(bounds).join(" · "));
    const rate=plan.rate;
    if(rate){
      const aggregation=rate.aggregation==="macro"?tr("分组等权","Equal groups"):tr("合并计数","Pooled counts");
      lines.push(plan.metric+" · "+aggregation+" · "+rate.groups.map(g=>g.name+" ("+g.numerator+" / "+g.denominator+")").join(" · ")+
        tr(" · 缺项或零分母不参与选优"," · Missing counts or a zero denominator disqualify a run"));
    }
    return lines;
  }

  function problems(result,plan,tr){
    if(result.state!=="succeeded")return [];
    const reasons=(result.violations||[]).map(rule=>{
      const value=result.metrics?.[rule.metric];
      return tr("不满足追加条件","Expansion blocked")+" · "+bounds(rule)+" · "+
        (Number.isFinite(value)?tr("实测 ","Observed ")+value:tr("缺失","Missing"));
    });
    if(plan.rate && result.score==null)reasons.push(tr("计数无效、缺失或比率与原列重名，无法选优。","Invalid or missing counts or a name collision prevent selection."));
    return reasons;
  }

  function compare(rows,objectives) {
    if(objectives.length<2||new Set(objectives.map(o=>o.key)).size!==objectives.length)
      throw Error("Select at least two distinct metrics");
    const better=(a,b,o)=>o.minimize?a[o.key]<b[o.key]:a[o.key]>b[o.key];
    const results=rows.map(row=>{
      const missing=objectives.filter(o=>!Number.isFinite(row.metrics?.[o.key]));
      const exceeded=objectives.filter(o=>Number.isFinite(o.limit)&&better({[o.key]:o.limit},row.metrics||{},o));
      const reason=row.state!=="succeeded"?"unfinished":!row.allowed?"review":row.blocked?"blocked":
        missing.length?"missing":exceeded.length?"limit":null;
      return {row,reason,missing,exceeded};
    });
    for(const a of results) {
      if(a.reason)continue;
      const dominates=({row:b,reason})=>!reason&&!objectives.some(o=>better(a.row.metrics,b.metrics,o))&&
        objectives.some(o=>better(b.metrics,a.row.metrics,o));
      a.dominatedBy=results.filter(dominates).map(b=>b.row.id);
    }
    return results;
  }

  function panel({plan,results,comparison,base},tr,state={}) {
    const el=(tag,text="",className="")=>Object.assign(document.createElement(tag),{textContent:text,className});
    const note=t=>el("p",t,"lab-muted");
    const rows=[{id:plan.baseline,state:"succeeded",metrics:comparison.baseline,score:base},...results]
      .map((r,i)=>({...r,allowed:comparison.allowed[i]===true,
        blocked:i>0 && problems(r,plan,tr).length>0,
        metrics:plan.rate?{...r.metrics,[plan.metric]:r.score}:r.metrics}));
    const keys=[...new Set([plan.metric,...rows.flatMap(r=>Object.keys(r.metrics||{}))])];
    const box=el("details","","lab-panel pareto-panel");
    box.append(el("summary",tr("多目标比较 · Pareto 前沿","Trade-offs · Pareto frontier")));
    const body=el("div","","lab-stack");
    box.append(body);
    body.append(note(tr("选择至少两项同口径指标。保留没有其他运行在所有指标上都不差、且至少一项更好的结果。按原始值比较，不改变实验调度。",
      "Use at least two comparable metrics. Keep runs no other run matches or beats on all objectives while improving at least one. This does not change scheduling.")));
    if(!comparison.locked)body.append(note(tr("环境未锁定，请核对可比性。","Environment unlocked. Check comparability.")));
    if(keys.length<2){
      body.append(note(tr("请在 metrics.csv 额外报告耗时、内存或其他数值指标。时限不会当作实测耗时。",
        "Report another numeric metric such as duration or memory in metrics.csv. Time limits do not measure duration.")));
      return box;
    }
    state.fields??=new Map();
    const fields=keys.map((key,i)=>{
      const line=el("div","","lab-row");
      const label=el("label"), check=el("input");
      const prev=state.fields.get(key);
      check.type="checkbox"; check.checked=prev?.checked??i<2;
      label.append(check,el("span",key));
      const direction=el("select");
      direction.setAttribute("aria-label",key+tr(" 优化方向"," direction"));
      direction.add(new Option(tr("越低越好","Minimize"),"min"));
      direction.add(new Option(tr("越高越好","Maximize"),"max"));
      direction.value=prev?.direction??(key===plan.metric&&!plan.minimize?"max":"min");
      const bound=el("input");
      bound.type="number";bound.step="any";bound.value=prev?.limit??"";
      function sync(){
        bound.disabled=direction.disabled=!check.checked;
        bound.placeholder=direction.value==="min"?tr("上限（可选）","Max (optional)"):tr("下限（可选）","Min (optional)");
        bound.setAttribute("aria-label",key+" "+bound.placeholder);
        state.fields.set(key,{checked:check.checked,direction:direction.value,limit:bound.value});
      }
      sync();
      line.append(label,direction,bound);
      line.oninput=()=>{sync();draw();};
      body.append(line);
      return {key,check,direction,bound};
    });
    const output=el("div","","lab-stack");
    body.append(output);
    function draw(){
      const chosen=fields.filter(f=>f.check.checked);
      if(chosen.length<2||chosen.some(f=>!f.bound.validity.valid)){
        output.replaceChildren(note(tr("请检查筛选条件并至少选择两项指标。","Check limits and select at least two metrics.")));return;
      }
      const objectives=chosen.map(f=>({key:f.key,minimize:f.direction.value==="min",limit:f.bound.valueAsNumber}));
      const compared=compare(rows,objectives);
      const front=compared.filter(r=>r.dominatedBy?.length===0);
      output.replaceChildren(el("strong",tr("前沿方案 ","On frontier ")+front.length+" / "+rows.length));
      const names=new Map(rows.map((r,i)=>[r.id,i===0?tr("基线","Baseline"):i<3?"AB"[i-1]:"#"+(i-2)]));
      const list=items=>items.map(o=>o.key).join(", ");
      for(const {row,reason,missing,exceeded,dominatedBy} of compared){
        const message={
          blocked:tr("不符合已锁定的追加条件","Ineligible under the locked plan"),
          review:tr("来源待复核","Review source"),unfinished:tr("未成功完成","Not completed"),
          limit:tr("超出约束 ","Outside limits ")+list(exceeded),
          missing:tr("缺少指标 ","Missing ")+list(missing)
        }[reason]||(dominatedBy.length?tr("优于此方案的运行 ","Dominated by ")+dominatedBy.map(k=>names.get(k)).join(", "):tr("位于前沿","On frontier"));
        const parts=objectives.map(o=>o.key+" "+(Number.isFinite(row.metrics?.[o.key])?row.metrics[o.key]:"—"));
        const item=el("div");
        item.dataset.tradeoff=reason||(dominatedBy.length?"dominated":"frontier");
        item.append(el("strong",names.get(row.id)+" · "+message),el("p",parts.join(" · ")),note(row.id));
        output.append(item);
      }
    }
    draw();
    box.open=!!state.open;
    box.ontoggle=()=>{state.open=box.open;};
    return box;
  }
  return {compare,panel,describe,problems};
})();
