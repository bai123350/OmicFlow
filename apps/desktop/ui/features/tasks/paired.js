"use strict";

(() => {
  const tr = (zh,en) => window.KagentLocale.text(zh,en);
  function el(tag,text="") {
    const node=document.createElement(tag);
    node.textContent=text;
    return node;
  }
  function format(result) {
    const {n,coverage,conflicts,counts,bounds}=result;
    const coverageText=tr("配对覆盖 ","Matched ")+coverage+"/"+n+tr("，真值冲突 ",", conflicting truths ")+conflicts;
    if (!counts) return coverageText+tr("。不具备配对资格。",". Ineligible for paired comparison.");
    const pp=k=>Number((100*k/n).toFixed(4)).toString();
    return coverageText+tr("。两边都对 ",". Both correct ")+counts[0]+tr("，仅 A 对 ",", A only ")+counts[1]+
      tr("，仅 B 对 ",", B only ")+counts[2]+tr("，两边都错 ",", both wrong ")+counts[3]+
      " · B − A = "+pp(counts[2]-counts[1])+tr(" 个百分点"," pp")+
      (bounds ? tr(" · 配对 Bootstrap 95% 百分位区间 "," · Paired bootstrap 95% percentile interval ")+
        "["+bounds.map(pp).join(", ")+"]"+tr(" 个百分点。仅反映经验重抽样分布。"," pp. Empirical resampling distribution only.")
        :tr(" · 仅描述，未计算区间。"," · Descriptive only. No interval."));
  }

  function panel(plan,metric) {
    const panel=el("details"), form=el("div"), result=el("p");
    panel.className="pair-audit";
    form.className="lab-stack";
    panel.append(el("summary",tr("配对比较资格 · 尚未联查","Pair eligibility · unchecked")),form);
    if (metric.status!=="comparable" || metric.prediction_verification!=="verified" ||
        metric.observation_verification!=="verified" || metric.split_verification!=="verified" ||
        metric.rows.length<2) {
      form.append(el("p",tr("同一口径、划分和逐样本预测均通过核验后，方可联查。",
        "Comparable metrics, verified split, observations and predictions are required.")));
      return panel;
    }
    const projectPath=plan.project,sessionId=window.KagentChat.sessionId;
    const current=()=>panel.isConnected && document.body.dataset.view==="workspace" &&
      projectPath===history.state?.project?.path && sessionId===window.KagentChat.sessionId;
    const field=(name,title,input=el("input"))=>{
      input.name=name;
      const label=el("label",title+" ");
      label.append(input);form.append(label);
      return input;
    };
    const check=(name,title)=>{
      const input=field(name,title);
      input.type="checkbox";
      return input;
    };
    form.append(el("p",tr("只在所选 Linux 节点读取两份已有的 predictions.csv。按原回执摘要锁定版本，只返回汇总，不搬运文件。",
      "Read both existing predictions.csv files on one Linux node. Receipt digests pin the versions. Only summaries return.")));
    const host=field("host",tr("联查节点","Audit host"),el("select"));
    function refreshHosts(){
      const previous=host.value;
      host.replaceChildren(new Option(tr("选择已授权的节点","Select an authorized node"),""));
      for (const node of window.KagentFleet.nodes()) if (!node.local) host.add(new Option(node.host,node.host));
      host.value=previous;
    }
    refreshHosts();
    const sides=["A","B"].map((side,i)=>{
      const select=field(side,side,el("select"));
      for (const [index,row] of metric.rows.entries())
        select.add(new Option(row.host+" · "+row.predictions_file_sha256.slice(0,12),String(index)));
      select.value=String(i);
      const dir=field("root"+side,side+tr(" 在联查节点上的绝对目录"," absolute directory on audit host"));
      dir.placeholder="/mnt/shared/"+side;
      return {select,dir};
    });
    const labels=field("labels",tr("允许的标签编码，每行一个","Allowed labels, one per line"),el("textarea"));
    labels.placeholder="0\n1";labels.rows=2;
    const authorized=check("authorized",tr("有权联查这两份原件，已确认任务和标签含义一致","Authorized for both files. Same task and label meanings confirmed."));
    const independent=check("independent",tr("每个样本键代表一个独立观测单位，可计算配对区间","Each sample key is an independent unit. Compute an interval."));
    const button=el("button",tr("在该节点核对","Audit on this node"));
    button.type="button";result.setAttribute("role","status");
    form.append(button,result);
    let revision=0,pending=false;
    function reset(event){
      revision++;
      if (event && ![authorized,independent].includes(event.target)) authorized.checked=independent.checked=false;
      result.textContent="";
      panel.firstChild.textContent=tr("配对比较资格 · 尚未联查","Pair eligibility · unchecked");
      button.disabled=pending||!authorized.checked||!host.value||!labels.value.trim()||
        sides.some(s=>!s.dir.value.startsWith("/"))||sides[0].select.value===sides[1].select.value;
    }
    reset();
    panel.addEventListener("toggle",()=>{
      if (!panel.open) return;
      const old=host.value;
      refreshHosts();
      if (host.value!==old) reset({target:host});
    });
    form.addEventListener("input",reset);
    button.onclick=async()=>{
      if (!current()||pending||button.disabled) return;
      const rows=sides.map(s=>metric.rows[Number(s.select.value)]);
      const request={host:host.value,ordinals:rows.map(r=>r.ordinal),hashes:rows.map(r=>r.predictions_file_sha256),
        roots:sides.map(s=>s.dir.value),labels:labels.value.trim().split(/\r?\n/),authorized:authorized.checked,independent:independent.checked};
      pending=true;
      reset();
      const active=revision;
      result.textContent=tr("正在联查…","Checking…");
      try {
        const reply=await window.__TAURI__.core.invoke("research_paired_predictions",{projectPath,sessionId,taskId:plan.task_id,request});
        if (!current() || active!==revision) return;
        panel.firstChild.textContent=reply.counts?tr("配对比较资格 · 真值一致","Pair eligibility · truths agree"):
          tr("配对比较资格 · 不通过","Pair eligibility · ineligible");
        result.textContent=format(reply);
      } catch(error) {
        if(current()&&active===revision) result.textContent=String(error);
      } finally {
        pending=false;
        if (active!==revision) reset();
        else button.disabled=false;
      }
    };
    return panel;
  }
  window.OmicFlowPaired={panel};
})();
