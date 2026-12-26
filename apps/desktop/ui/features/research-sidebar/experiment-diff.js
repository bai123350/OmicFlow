"use strict";

(() => {
  const canonical = value => {
    if (Array.isArray(value)) return value.map(canonical);
    if (!value || typeof value !== "object") return value;
    return Object.fromEntries(Object.keys(value).sort().map(key => [key,canonical(value[key])]));
  };
  function compare(run, next) {
    const old = run.recipe, recipe = next.recipe, receipt = run.receipt || {};
    const prev = old.environment_lock, lock = recipe.environment_lock;
    const rows = [];
    const record = (name, before, after, required = false) => {
      const state = required && (before == null || after == null) ? "unknown" :
        JSON.stringify(canonical(before)) === JSON.stringify(canonical(after)) ? "same" : "changed";
      rows.push({name,before,after,state});
    };
    const mapping = (key, a = {}, b = {}) => {
      for (const k of new Set([...Object.keys(a),...Object.keys(b)])) record(key+"."+k,a[k],b[k]);
    };
    for (const key of ["host","root","script","dataset_output","input_check"]) record(key,old[key],recipe[key]);
    if (old.script_sha256 !== recipe.script_sha256) record("script.registered",old.script_sha256,recipe.script_sha256,true);
    record("script.sha256",receipt.script_sha256,recipe.script_sha256,true);
    record("input",run.input,next.input);
    record("input.path",old.inputs[run.input],recipe.inputs[next.input],true);
    record("input.sha256",receipt.input_sha256,lock?.inputs?.[next.input],true);
    record("environment.sha256",receipt.environment?.sha256,lock?.sha256,true);
    // A registered lock states an expectation. A failed run may never have measured it.
    const measured = (key, registration, actual, proposed) => {
      for (const field of new Set([registration,actual,proposed].flatMap(obj => Object.keys(obj || {})))) {
        record(key+"."+field,actual?.[field],proposed?.[field],true);
      }
    };
    measured("environment",prev?.manifest,receipt.environment?.manifest,lock?.manifest);
    mapping("companion",old.companions || {},recipe.companions || {});
    const hashes=Object.fromEntries(Object.entries(receipt.companions || {}).map(([k,v])=>[k,v.sha256]));
    measured("companion.sha256",prev?.companions,hashes,lock?.companions);
    mapping("params",run.params,next.params);
    record("timeout_seconds",run.timeout_seconds,next.seconds,true);
    return rows;
  }

  function render(root,{runs,prior,next,tr,verify}) {
    const wasOpen = root.querySelector("details")?.open;
    root.replaceChildren();
    const choices = runs.filter(r=>r.recipe.name===next.recipe.name && r.receipt);
    if (!choices.length) return;
    const make=(tag,text)=>{
      const el=document.createElement(tag);
      el.textContent=text;
      return el;
    };
    const panel=make("details",""), title=make("summary",""), comparison=make("div","");
    panel.open=Boolean(prior || wasOpen);
    const reference=make("select","");
    reference.setAttribute("aria-label",tr("差异参考运行","Run to compare"));
    for(const r of choices) reference.add(new Option(r.run_id+" · "+r.receipt.status,r.run_id));
    const selected=prior?.run_id || root.dataset.reference;
    if(choices.some(r=>r.run_id===selected))reference.value=selected;
    panel.append(title,reference,comparison);
    root.append(panel);
    function refresh(){
      root.dataset.reference=reference.value;
      const run=choices[reference.selectedIndex],receipt=run.receipt;
      const rows=compare(run,next);
      const changed=rows.filter(r=>r.state==="changed"),unknown=rows.filter(r=>r.state==="unknown");
      title.textContent=tr("重跑前核对","Before rerunning")+" · "+changed.length+tr(" 项变化"," changed")+" · "+
        unknown.length+tr(" 项待核"," unknown");
      comparison.replaceChildren(make("p",tr("对照本会话的历史回执与当前登记。当前文件仍须在执行时核对。预登记复算和重复实验均实际运行。","Compare this session’s receipt with the registration. Current files still require runtime checks. Recomputations and replicates always run.")));
      const list=make("dl","");
      const format=x=>x==null?"—":typeof x==="string"?x:JSON.stringify(x);
      const labels={changed:tr("变化","Changed"),unknown:tr("待核","Unknown"),same:tr("一致","Same")};
      const fields={host:"服务器",root:"目录",script:"脚本",input:"输入",dataset_output:"输出数据集",
        input_check:"输入预检",environment:"环境",companion:"伴随文件",params:"参数",timeout_seconds:"超时（秒）"};
      for(const row of [...changed,...unknown,...rows.filter(r=>r.state==="same")]){
        const term=make("dt",labels[row.state]+" · "+tr(fields[row.name.split(".")[0]]+" ","")+row.name);
        term.dataset.difference=row.state;
        const val=make("dd",format(row.before)+(row.state==="same"?"":" → "+format(row.after)));
        val.translate=false;val.style.overflowWrap="anywhere";
        list.append(term,val);
      }
      comparison.append(list);
      const files=receipt.artifacts || [];
      if(receipt.status!=="succeeded" || !files.length){
        comparison.append(make("p",tr("旧运行未成功或没有产物记录，不能复用。","Prior run unsuccessful or missing artifacts. Cannot reuse.")));
        return;
      }
      comparison.append(make("strong",tr("历史产物与脚本","Prior artifacts and script")));
      for(const file of files){
        const button=make("button",tr("离线核验原件","Verify archived copy"));
        const result=make("span",tr(" 未核验，不能复用"," Unverified. Cannot reuse."));
        button.type="button";
        button.onclick=async()=>{
          button.disabled=true;
          result.textContent=tr(" 核验中…"," Checking…");
          try {
            const item=await verify(run,file);
            if(!item.archived || item.run_id!==run.run_id || item.name!==file.name ||
                item.sha256!==file.sha256 || item.script_sha256!==run.recipe.script_sha256)
              throw Error(tr("历史摘要不一致","Digest mismatch"));
            result.textContent=tr(" 旧产物与脚本归档一致，仍需实际运行"," Archive matches. A new run is still required.");
          }catch(e){
            result.textContent=tr(" 原件缺失或核验失败，不能复用。"," Missing or unverified. Cannot reuse. ")+String(e);
          }finally{button.disabled=false;}
        };
        comparison.append(make("p",file.name+" · "+file.sha256),button,result);
      }
    }
    reference.onchange=refresh;
    refresh();
  }
  if(typeof module!=="undefined")module.exports={compare};
  else window.OmicFlowExperimentDiff={render};
})();
