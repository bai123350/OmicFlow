"use strict";

window.KagentPeerReview = ({el,tr,save}) => {
  const note = text => el("p",text,"desk-small");
  function panel(v,index,claim) {
    const box=el("details","","peer-review");
    const summary=el("summary","");
    box.append(summary);
    const labels={
      accept:tr("接受","Accept"),
      needs_evidence:tr("需补证","Needs evidence"),
      reject:tr("退回","Reject")
    };
    const history=el("details","","peer-history");
    const status=note("");
    status.setAttribute("role","status");
    function refresh() {
      const entries=v.peer.entries.filter(e=>e.claim===index);
      const label=index===null ? tr("复核本次分析","Review this run") : tr("复核判断 #","Review claim #")+(index+1);
      summary.textContent=label+(entries.length ? tr(" · 已有意见 "," · Reviews ")+entries.length : "");
      history.hidden=!entries.length;
      history.replaceChildren(el("summary",tr("查看已有意见","Show previous opinions")));
      for(const e of entries) {
        const entry=el("div","","peer-entry");
        entry.append(el("strong",labels[e.decision]+" · "+e.reviewer),
          note(new Date(e.created).toLocaleString()+tr(" · 会话 "," · Chat ")+e.session),el("p",e.reason));
        history.append(entry);
      }
    }
    refresh();
    if(v.data.validation_warning){
      if(!history.hidden){
        summary.textContent=tr("历史复核意见 · 已暂停引用","Past reviews · Use suspended");
        history.open=true;
        box.append(history);
      } else box.hidden=true;
      return box;
    }
    const allowed=v.peer.can_accept[index??0]===true;
    const form=el("form","","peer-form");
    const fields=el("div","","desk-row");
    const reviewer=el("input","");
    reviewer.name="reviewer";
    reviewer.placeholder=tr("复核人或代号","Reviewer or alias");
    reviewer.maxLength=64;
    const decision=el("select","");
    decision.name="decision";
    decision.setAttribute("aria-label",tr("复核意见","Review decision"));
    for(const [value,text] of Object.entries({"":tr("选择意见","Choose a decision"),...labels})){
      const option=el("option",text);
      option.value=value;
      option.disabled=value==="accept"&&!allowed;
      decision.append(option);
    }
    const reason=el("textarea","");
    reason.name="reason";
    reason.rows=2;
    reason.placeholder=tr("说明理由，指出已核对的依据或缺失的证据","Explain the decision and what was checked or missing");
    reason.maxLength=1024;
    for(const control of [reviewer,decision,reason]){
      control.required=true;
      if(control.placeholder) control.setAttribute("aria-label",control.placeholder);
      control.oninput=()=>control.setCustomValidity("");
    }
    const submit=el("button",tr("保存复核意见","Save review"),"study-submit");
    submit.type="submit";
    fields.append(reviewer,decision);
    form.append(fields,reason,submit);
    form.onsubmit=async e=>{
      e.preventDefault();
      for(const control of [reviewer,reason]){
        if(!control.value.trim()){
          control.setCustomValidity(tr("请填写内容。","Enter a value."));
          control.reportValidity();
          return;
        }
      }
      if(!decision.value || (!allowed && decision.value==="accept"))return;
      submit.disabled=true;
      status.textContent=tr("正在保存…","Saving…");
      try {
        const saved=await save(v,{kind:"review",target:v.id,digest:v.digest,claim:index,
          reviewer:reviewer.value.trim(),decision:decision.value,reason:reason.value.trim()});
        if(!saved)return;
        form.reset();
        delete form.dataset.edited;
        refresh();
        history.open=true;
        status.textContent=tr("已保存到 v","Saved to v")+v.id+tr("，原始记录未改动。",". Original evidence unchanged.");
      } catch(error) {
        status.textContent=String(error);
      } finally {
        submit.disabled=false;
      }
    };
    box.append(note(tr("复核人由填写者声明。意见仅保存在本机，不改变证据状态。",
      "Self-reported reviewer. Local opinions do not change evidence status.")));
    if(!allowed)box.append(el("p",index===null
      ?tr("回执未通过校验，暂不能接受。","Receipt checks failed. Acceptance is unavailable.")
      :tr("引文缺失、截断或有冲突，暂不能接受。","Missing, truncated or conflicting evidence prevents acceptance."),"desk-warning"));
    const target=index===null ? tr("分析回执","Analysis receipt") : tr("判断 #","Claim #")+(index+1);
    box.append(window.KagentDeskReview.invitation(v,index,claim),
      note(tr("录入前请核对","Check before recording")+" · v"+v.id+" · "+target+" · SHA-256 "+v.digest.slice(0,12)+"…"),
      form,status,history);
    return box;
  }
  return panel;
};
