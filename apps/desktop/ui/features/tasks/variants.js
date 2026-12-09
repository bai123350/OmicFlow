"use strict";

(() => {
  const get = id => document.getElementById(id);
  const panel = get("plan-variants"), historyBox = get("plan-variant-history");
  const create = get("plan-variant-create"), form = get("plan-variant-form");
  const submit = get("variant-submit"), directories = get("variant-directories");
  const error = get("variant-error");
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  const labels = {succeeded:"已完成", failed:"失败", blocked:"受阻", cancelled:"已取消", queued:"已排队",
    starting:"正在启动", running:"运行中", waiting:"等待", paused:"已暂停", unknown:"待核对"};
  const changeLabels = {matched:"与实验记录一致", different:"与实验记录不符", unverified:"缺少核验依据", declared:"用户声明"};
  const terminal = new Set(["succeeded", "failed", "blocked", "cancelled"]);
  const project = () => document.body.dataset.view === "workspace" ? history.state?.project?.path : null;
  const unacknowledged = new Map();
  let scope = null;
  let timer;

  function node(tag, text, literal = false) {
    const item = document.createElement(tag);
    item.textContent = text;
    if (literal) item.translate = false;
    return item;
  }

  function active(view) {
    return scope === view && get("task-history").open && project() === view.projectPath &&
      window.KagentChat.sessionId === view.sessionId;
  }

  function hide() {
    clearTimeout(timer);
    scope = null;
    form.reset();
    directories.replaceChildren();
    historyBox.replaceChildren();
    error.textContent = "";
    create.open = false;
    panel.hidden = create.hidden = error.hidden = true;
  }

  function link(id, label) {
    const view = scope;
    const button = node("button", label);
    button.type = "button";
    button.className = "plan-source-link";
    button.title = id;
    button.onclick = () => {
      if (active(view)) window.OmicFlowTasks.open(id, true, {scopeToSession:true});
    };
    return button;
  }

  function relation(record, parent) {
    const item = document.createElement("article");
    const changes = record.changes;
    const id = parent ? record.parent_id : record.child_id;
    const status = node("p", "");
    status.append(node("span", "变体状态"), " · ", node("span", labels[record.state] ?? record.state));
    item.append(link(id, parent ? "查看基线计划" : "查看变体计划"), " ", node("code", id, true),
      node("p", `${changes.variable} · ${changes.baseline_value} → ${changes.variant_value}`, true),
      node("p", changes.reason, true), status);
    if (record.failure) item.append(node("p", record.failure, true));
    return item;
  }

  function comparison(pair) {
    const section = document.createElement("section");
    section.className = "variant-comparison";
    section.append(node("h4", pair.host, true));
    for (const [label, state, failure, path] of [
      ["基线", pair.baseline_state, pair.baseline_failure, pair.baseline_workdir],
      ["变体", pair.variant_state, pair.variant_failure, pair.variant_workdir],
    ]) {
      const line = node("p", "");
      line.append(node("span", label), " · ", node("span", labels[state] ?? state), " · ", node("code", path, true));
      if (failure) line.append(" · ", node("span", failure, true));
      section.append(line);
    }
    if (pair.change_check) {
      const check = pair.change_check;
      const line = node("p", "");
      line.append(node("span", changeLabels[check.status] ?? "变量待核对"), " · ", node("span", check.detail));
      section.append(line);
    }
    for (const result of pair.results) {
      section.append(window.OmicFlowComparison.card(result, false, ["基线", "变体"]));
    }
    if (!pair.results.length) section.append(node("p", "尚无可核对的指标。"));
    return section;
  }

  function setDirectories(steps) {
    const metricSteps = steps.filter(step => step.kind === "metrics");
    const key = JSON.stringify(metricSteps.map(step => [step.ordinal, step.host, step.workdir]));
    if (key === scope.directoryKey) return;
    scope.directoryKey = key;
    directories.replaceChildren(...metricSteps.map(step => {
      const label = document.createElement("label");
      const input = document.createElement("input");
      input.dataset.ordinal = step.ordinal;
      input.required = true;
      input.placeholder = "/path/to/variant";
      input.spellcheck = false;
      const baseline = node("small", "");
      baseline.append(node("span", "基线目录"), " · ", node("code", step.workdir, true));
      label.append(node("span", step.host, true), baseline, input);
      return label;
    }));
  }

  function showError(reason) {
    error.textContent = String(reason);
    error.hidden = false;
    panel.hidden = false;
  }

  async function refresh(view) {
    if (!active(view) || view.reading) return;
    clearTimeout(timer);
    view.reading = true;
    const {projectPath, sessionId, taskId} = view;
    try {
      const family = await invoke("research_experiment_family", {projectPath, sessionId, taskId});
      if (!active(view)) return;
      if (!family) { hide(); return; }
      const key = JSON.stringify(family);
      if (key !== view.historyKey) {
        view.historyKey = key;
        const entries = [];
        if (family.parent) entries.push(relation(family.parent, true));
        for (const pair of family.comparisons) entries.push(comparison(pair));
        for (const record of family.children) entries.push(relation(record, false));
        historyBox.replaceChildren(...entries);
      }
      view.canDerive = family.can_derive;
      create.hidden = !view.canDerive;
      panel.hidden = create.hidden && !historyBox.childElementCount;
      if (view.canDerive) setDirectories(view.plan.steps);
      if (!view.createError) error.hidden = true;
      if (family.children.some(record => !terminal.has(record.state)) ||
          (family.parent && !terminal.has(family.parent.state))) {
        timer = setTimeout(() => refresh(view), 4000);
      }
    } catch (reason) {
      if (active(view)) { view.canDerive = false; create.hidden = true; showError(reason); }
    } finally {
      view.reading = false;
    }
  }

  function show(plan) {
    const sessionId = window.KagentChat.sessionId;
    if (!Number.isSafeInteger(sessionId) || !project() || project() !== plan.project) { hide(); return; }
    if (scope?.taskId !== plan.task_id || scope.sessionId !== sessionId || scope.projectPath !== project()) {
      hide();
      scope = {taskId:plan.task_id, projectPath:project(), sessionId};
      submit.disabled = false;
    }
    scope.plan = plan;
    void refresh(scope);
  }

  form.onsubmit = async event => {
    event.preventDefault();
    const view = scope;
    if (!view || !active(view) || !view.canDerive || submit.disabled || !form.reportValidity()) return;
    const changes = {
      variable:get("variant-variable").value.trim(), baseline_value:get("variant-baseline").value.trim(),
      variant_value:get("variant-value").value.trim(), reason:get("variant-reason").value.trim(),
      targets:[...directories.querySelectorAll("input")].map(input => ({ordinal:Number(input.dataset.ordinal), workdir:input.value.trim()})),
    };
    const scopeKey = JSON.stringify([view.projectPath, view.sessionId, view.taskId]);
    const signature = JSON.stringify(changes);
    let retry = unacknowledged.get(scopeKey);
    if (retry?.signature !== signature) {
      retry = {signature, id:crypto.randomUUID()};
      unacknowledged.set(scopeKey, retry);
    }
    const args = {projectPath:view.projectPath, sessionId:view.sessionId, parentId:view.taskId, requestId:retry.id, changes};
    submit.disabled = true;
    view.createError = false;
    error.hidden = true;
    try {
      const id = await invoke("derive_research_experiment", args);
      if (unacknowledged.get(scopeKey) === retry) unacknowledged.delete(scopeKey);
      document.dispatchEvent(new Event("kagent:research-overview-invalidated"));
      if (active(view)) window.OmicFlowTasks.open(id, true, {scopeToSession:true});
    } catch (reason) {
      if (active(view)) { view.createError = true; showError(reason); }
    } finally {
      if (active(view)) submit.disabled = false;
    }
  };

  document.addEventListener("kagent:chat-session-changed", hide);
  document.addEventListener("kagent:project-opened", hide);
  document.addEventListener("kagent:workspace-left", hide);
  window.OmicFlowVariants = {show, hide};
})();
