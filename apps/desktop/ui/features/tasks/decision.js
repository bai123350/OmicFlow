"use strict";

(() => {
  const get = id => document.getElementById(id);
  const panel = get("plan-decisions");
  const select = get("plan-model");
  const save = get("plan-model-save");
  const field = get("plan-answer");
  const answerForm = get("plan-answer-form");
  const send = get("plan-answer-send");
  const error = get("plan-decision-error");
  const states = {ready:"待规划", thinking:"模型正在决策", waiting_evidence:"等待证据",
    needs_clarification:"等待你的回答", completed:"决策完成", no_progress:"连续提案无进展",
    budget_exhausted:"已达轮数上限", model_error:"模型调用中断"};
  let task = null;
  let revision = 0;
  let decision;
  let operation = 0;
  let busy = false;
  let stopped = false;
  let saved = "";
  let questionKey = "";
  let optionList = "";
  let refresh;

  function modelKey(model) {
    return JSON.stringify({provider:model.provider, model:model.model || null, ...(model.base_url && {base_url:model.base_url})});
  }
  function enable() {
    const retry = decision?.status === "model_error" && select.value === saved;
    save.textContent = retry ? "重试此模型" : "应用到此任务";
    select.disabled = busy || stopped;
    save.disabled = busy || stopped || !select.value || (!retry && select.value === saved);
    field.disabled = busy || stopped;
    send.disabled = busy || stopped || !field.value.trim();
  }
  function hide() {
    ++operation;
    task = null;
    busy = false;
    saved = optionList = questionKey = "";
    panel.hidden = true;
    field.value = "";
    error.hidden = true;
  }
  function show(plan, reload) {
    if (task !== plan.task_id) hide();
    task = plan.task_id;
    refresh = reload;
    decision = plan.decision;
    stopped = Boolean(plan.control && (plan.control.sealed || plan.control.state !== "active"));
    revision = decision?.revision || 0;
    const current = decision?.model || {provider:"local", model:null};
    const actual = modelKey(current);
    const options = new Map((window.KagentModels?.options || []).map(model =>
      [modelKey(model), model.provider === "local" ? "本地模式" : [model.label || model.model, model.provider, model.base_url].filter(Boolean).join(" · ")]));
    if (!options.has(actual)) options.set(actual, current.model || "本地模式");
    const key = JSON.stringify([...options]);
    if (key !== optionList || saved !== actual) {
      const draft = saved === actual && options.has(select.value) ? select.value : actual;
      select.replaceChildren(...Array.from(options, ([value, label]) => new Option(label, value)));
      select.value = draft;
      saved = actual;
      optionList = key;
    }
    const local = current.provider === "local";
    get("plan-rounds").textContent = decision ? `${decision.rounds} / ${decision.limit} 轮` : "";
    get("plan-decision-state").textContent = local ? "本地模式 · 按显式步骤执行" : states[decision.status] || decision.status;
    const detail = get("plan-decision-detail");
    detail.textContent = local || decision.detail === decision.question?.question ? "" : decision.detail || "";
    detail.hidden = !detail.textContent;
    const approved = get("plan-approved");
    approved.textContent = !local && decision.approved?.length ? "已放行步骤 " + decision.approved.join("、") : "";
    approved.hidden = !approved.textContent;
    const question = !local && decision.status === "needs_clarification" && decision.question;
    const nextQuestion = question ? JSON.stringify([revision, question.slot, question.question]) : "";
    if (nextQuestion !== questionKey) field.value = "";
    questionKey = nextQuestion;
    answerForm.hidden = !question || stopped;
    get("plan-question").textContent = question ? question.question : "";
    panel.hidden = false;
    enable();
  }
  async function update(command, args) {
    if (busy || !task) return;
    const sequence = ++operation;
    busy = true;
    error.hidden = true;
    enable();
    try {
      await window.__TAURI__.core.invoke(command, {taskId:task, expectedRevision:revision, ...args});
      document.dispatchEvent(new Event("kagent:research-overview-invalidated"));
      if (sequence === operation) await refresh();
    } catch (e) {
      if (sequence === operation) {
        error.textContent = String(e);
        error.hidden = false;
        await refresh();
      }
    } finally {
      if (sequence === operation) { busy = false; enable(); }
    }
  }
  get("plan-model-form").onsubmit = event => {
    event.preventDefault();
    if (!save.disabled) update("select_research_model", {selection:JSON.parse(select.value)});
  };
  answerForm.onsubmit = event => {
    event.preventDefault();
    if (!send.disabled && !answerForm.hidden) update("answer_research_question", {answer:field.value.trim()});
  };
  select.onchange = field.oninput = enable;
  window.OmicFlowDecisions = {show, hide};
})();
