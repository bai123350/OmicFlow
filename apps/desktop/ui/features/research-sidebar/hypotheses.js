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
    get("generate").disabled = value;
    get("reload").disabled = value;
    for (const button of get("result").querySelectorAll("button")) button.disabled = value;
  }
  function show(view, id) {
    view.selectedId = id;
    const plan = view.plans.find(item => item.plan_id === id);
    const history = get("history");
    if (id && !plan && ![...history.options].some(option => option.value === id)) {
      const missing = new Option(tr("方案不可用","Plan unavailable"),id);
      missing.disabled = true;
      history.add(missing);
    }
    get("history-field").hidden = !view.plans.length && !id;
    history.value = id || "";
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
    get("history-field").hidden = !view.plans.length;
    for (const plan of view.plans) history.add(new Option(plan.phenomenon,plan.plan_id));
    const available = view.runs.filter(window.KagentHypothesisResult.verified);
    baseline.disabled = !available.length;
    baseline.replaceChildren(new Option(available.length ? tr("不指定基线","No baseline selected") : tr("暂无可用基线","No baseline available"),""));
    for (const run of available) {
      baseline.add(new Option(run.recipe.name + " · " + run.run_id,run.run_id));
    }
    if ([...baseline.options].some(item => item.value === choice)) baseline.value = choice;
    const metric = get("metric"), previous = metric.value;
    const names = new Set(available.flatMap(run => Object.keys(run.receipt.metrics || {})));
    metric.replaceChildren(new Option(tr("未指定","Unspecified"),""));
    for (const name of [...names].sort()) metric.add(new Option(name,name));
    if (names.has(previous)) metric.value = previous;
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
      if (document.activeElement === get("title")) {
        (view.selectedId ? get("result").querySelector(".hypothesis-observation") : get("observation"))?.focus({preventScroll:true});
      }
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
    const metric = get("metric").value, step = get("step").valueAsNumber;
    const seconds = get("seconds").valueAsNumber;
    if ((metric || get("step").value) && (!metric || !Number.isFinite(step) || step <= 0)) {
      get("limits").open = true;
      status(tr("请选择实测指标并填写大于零的读数步长。","Choose a metric and enter a positive reading step."),true);
      get(metric ? "step" : "metric").focus();
      return;
    }
    const limits = {instrument:metric ? {metric,step} : null,max_seconds:Number.isFinite(seconds) ? seconds : null};
    const key = JSON.stringify([phenomenon,baselineId,limits]);
    if (view.draft?.key !== key) view.draft = {key,requestId:crypto.randomUUID()};
    const {requestId} = view.draft;
    busy(view,true);
    status(tr("正在比较解释与可观测预测…","Comparing explanations and observable predictions…"));
    try {
      const plan = await invoke("generate_hypothesis_plan",{...view.scope,requestId,phenomenon,baselineId,limits});
      if (!current(view)) return;
      if (!scoped(plan,view) || plan.plan_id !== requestId || plan.phenomenon !== phenomenon || (plan.baseline_id ?? null) !== baselineId ||
          (plan.limits?.max_seconds ?? null) !== limits.max_seconds || plan.limits?.instrument?.metric !== limits.instrument?.metric ||
          plan.limits?.instrument?.step !== limits.instrument?.step) {
        throw Error(tr("收到的方案与请求不符。","The returned plan did not match the request."));
      }
      view.plans = [plan,...view.plans.filter(item => item.plan_id !== requestId)];
      view.draft = null;
      get("form").reset();
      histories(view);
      status();
      show(view,requestId);
      if (document.activeElement === document.body || document.activeElement === dialog) {
        get("result").querySelector(".hypothesis-observation")?.focus();
      }
    } catch (error) {
      if (current(view)) status(String(error),true);
    } finally {
      if (current(view)) busy(view,false);
    }
  }
  async function updateRun(view, plan, start) {
    if (!current(view) || view.busy || view.selectedId !== plan.plan_id) return;
    const restoreActionFocus = document.activeElement === get(start ? "start" : "refresh");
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
      if (current(view)) {
        busy(view,false);
        if (restoreActionFocus && (document.activeElement === document.body || document.activeElement === dialog)) {
          (get("refresh") || get("view-run") || get("start"))?.focus({preventScroll:true});
        }
      }
    }
  }
  function open(id = null, expected = null) {
    sync();
    const here = scope();
    if (entry.hidden || (expected && !sameScope(expected,here))) return;
    active = {scope:here,plans:[],runs:[],selectedId:id,busy:true};
    get("limits").open = false;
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
