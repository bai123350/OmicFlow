"use strict";

(() => {
  const get = id => document.getElementById("hypothesis-" + id);
  const dialog = document.getElementById("hypothesis-plans");
  const entry = document.getElementById("open-hypothesis-plans");
  const invoke = (command, args) => window.KagentNavigation.invoke(command,args);
  const tr = (zh, en) => window.KagentLocale.text(zh,en);
  let active = null;
  function scope() {
    return {projectPath:document.body.dataset.view === "workspace" && history.state?.project?.path,sessionId:window.KagentChat?.sessionId};
  }
  function sameScope(first,second) {
    return first.projectPath === second.projectPath && first.sessionId === second.sessionId;
  }
  function current(view) {
    return active === view && dialog.open && sameScope(view.scope,scope());
  }
  function scoped(row, view) {
    return row.project === view.scope.projectPath && row.session_id === view.scope.sessionId;
  }
  function sync() {
    const here = scope();
    entry.hidden = !(here.projectPath && Number.isSafeInteger(here.sessionId));
    if (active && !current(active)) {
      active = null;
      if (dialog.open) dialog.close();
      get("result").replaceChildren();
      get("history").replaceChildren();
      get("form").reset();
    }
  }
  function status(message = "", error = false) {
    get("status").textContent = message;
    get("status").classList.toggle("experiment-error",error);
  }
  function busy(view, value) {
    view.busy = value;
    get("history").disabled = value;
    get("form").querySelector("fieldset").disabled = value;
    get("reload").disabled = value;
    for (const button of get("result").querySelectorAll("button")) button.disabled = value;
  }
  function show(view, id) {
    view.selectedId = id;
    const plan = view.plans.find(item => item.plan_id === id);
    get("history").value = id || "";
    get("form").hidden = Boolean(id);
    const result = get("result");
    result.hidden = !plan;
    result.replaceChildren();
    if (!plan) {
      if (id) {
        status(tr("本会话中找不到该方案。","This plan could not be found in this chat."),true);
        get("reload").hidden = false;
      }
      return;
    }
    window.KagentHypothesisResult.render(result,plan,view.runs,{
      start:() => updateRun(view,plan,true),
      refresh:() => updateRun(view,plan,false),
      showRun:() => {
        if (!current(view) || view.selectedId !== id) return;
        dialog.close();
        window.KagentExperiments.showRun(id,view.scope);
      },
    });
  }
  function histories(view) {
    const history = get("history"), baseline = get("baseline"), choice = baseline.value;
    history.replaceChildren(new Option(tr("新建比较方案","New comparison"),""));
    for (const plan of view.plans) history.add(new Option(plan.phenomenon,plan.plan_id));
    baseline.replaceChildren(new Option(tr("不指定基线","No baseline selected"),""));
    for (const run of view.runs.filter(window.KagentHypothesisResult.verified)) {
      baseline.add(new Option(run.recipe.name + " · " + run.run_id,run.run_id));
    }
    if ([...baseline.options].some(item => item.value === choice)) baseline.value = choice;
  }
  async function load(view) {
    busy(view,true);
    get("reload").hidden = true;
    status(tr("正在读取方案和实验记录…","Loading plans and runs…"));
    try {
      const [plans,runs] = await Promise.all([
        invoke("hypothesis_plan_history",view.scope),invoke("registered_experiment_runs",view.scope),
      ]);
      if (!current(view)) return;
      view.plans = plans.filter(row => scoped(row,view));
      view.runs = runs.filter(row => scoped(row,view));
      histories(view);
      status();
      show(view,view.selectedId);
      busy(view,false);
    } catch (error) {
      if (!current(view)) return;
      status(String(error),true);
      get("reload").hidden = false;
      get("reload").disabled = false;
    }
  }
  async function generate(event) {
    event.preventDefault();
    const view = active;
    if (!view || !current(view) || view.busy || view.selectedId) return;
    const phenomenon = get("observation").value.trim(), baselineId = get("baseline").value || null;
    if (!phenomenon) {
      status(tr("请填写观测到的具体现象。","Enter an observed phenomenon."),true);
      get("observation").focus();
      return;
    }
    const key = JSON.stringify([phenomenon,baselineId]);
    if (view.draft?.key !== key) view.draft = {key,requestId:crypto.randomUUID()};
    const {requestId} = view.draft;
    busy(view,true);
    status(tr("正在比较解释与可观测预测…","Comparing explanations and observable predictions…"));
    try {
      const plan = await invoke("generate_hypothesis_plan",{...view.scope,requestId,phenomenon,baselineId});
      if (!current(view)) return;
      if (!scoped(plan,view) || plan.plan_id !== requestId || plan.phenomenon !== phenomenon || (plan.baseline_id ?? null) !== baselineId) {
        throw Error(tr("收到的方案与请求不符。","The returned plan did not match the request."));
      }
      view.plans = [plan,...view.plans.filter(item => item.plan_id !== requestId)];
      view.draft = null;
      get("form").reset();
      histories(view);
      status();
      show(view,requestId);
    } catch (error) {
      if (current(view)) status(String(error),true);
    } finally {
      if (current(view)) busy(view,false);
    }
  }
  async function updateRun(view, plan, start) {
    if (!current(view) || view.busy || view.selectedId !== plan.plan_id) return;
    busy(view,true);
    status(start ? tr("正在提交实验…","Submitting the experiment…") : tr("正在读取运行回执…","Reading the run receipt…"));
    try {
      const id = plan.plan_id;
      const run = start
        ? await invoke("start_hypothesis_experiment",{...view.scope,planId:id})
        : await invoke("refresh_registered_experiment",{...view.scope,requestId:id});
      if (!current(view)) return;
      if (run.run_id !== id || !scoped(run,view)) throw Error(tr("实验回执与方案不符。","The run receipt did not match this plan."));
      view.runs = [run,...view.runs.filter(item => item.run_id !== id)];
      histories(view);
      status();
      show(view,id);
    } catch (error) {
      if (current(view)) {
        status(String(error),true);
        get("reload").hidden = false;
      }
    } finally {
      if (current(view)) busy(view,false);
    }
  }
  function open(id = null, expected = null) {
    sync();
    const here = scope();
    if (entry.hidden || (expected && !sameScope(expected,here))) return;
    active = {scope:here,plans:[],runs:[],selectedId:id,busy:true};
    get("result").replaceChildren();
    get("result").hidden = true;
    get("form").reset();
    get("form").hidden = Boolean(id);
    histories(active);
    if (!dialog.open) dialog.showModal();
    void load(active);
  }
  get("form").onsubmit = generate;
  get("history").onchange = () => {
    if (!active || !current(active) || active.busy) return;
    status();
    get("reload").hidden = true;
    show(active,get("history").value || null);
  };
  entry.onclick = () => open();
  get("reload").onclick = () => { if (active && current(active)) void load(active); };
  dialog.addEventListener("close",sync);
  for (const name of ["kagent:chat-session-changed","kagent:project-opened","kagent:workspace-left","kagent:chat-context-updated"]) {
    document.addEventListener(name,sync);
  }
  window.KagentHypotheses = {open};
  sync();
})();
