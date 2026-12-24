"use strict";

(() => {
  const get = id => document.getElementById(id);
  const panel = get("plan-control");
  const note = get("plan-note");
  const error = get("plan-control-error");
  const confirmation = get("plan-cancel-review");
  const states = {active:"进行中", paused:"已暂停", cancelling:"取消待确认", cancelled:"已取消"};
  const actions = {pause:"暂停任务", resume:"恢复任务", supplement:"补充研究要求",
    cancel:"请求取消", cancel_confirmed:"取消已确认"};
  let task = null;
  let control;
  let generation = 0;
  let busy = false;
  let retry = null;
  let reload;

  function confirmCancel(open) {
    confirmation.hidden = !open;
    get("plan-cancel").setAttribute("aria-expanded", String(open));
  }
  function hide() {
    ++generation;
    task = null;
    busy = false;
    retry = null;
    control = undefined;
    panel.hidden = true;
    note.value = "";
    note.setCustomValidity("");
    get("plan-audit").open = get("plan-note-box").open = false;
    confirmCancel(false);
    error.hidden = true;
  }
  function enable() {
    const active = control?.state === "active" && !control.sealed;
    const paused = control?.state === "paused" && !control.sealed;
    const mayChange = active || paused;
    for (const [id, visible] of [["plan-pause",active],["plan-resume",paused],["plan-cancel",mayChange]]) {
      get(id).hidden = !visible;
      get(id).disabled = !visible || busy;
    }
    get("plan-cancel-confirm").disabled = busy || !mayChange;
    get("plan-cancel-back").disabled = busy;
    get("plan-note-box").hidden = !mayChange;
    note.disabled = busy || !mayChange;
    get("plan-note-send").disabled = note.disabled || !note.value.trim();
  }
  function show(plan, refresh) {
    if (!plan.control) { hide(); return; }
    if (task !== plan.task_id) hide();
    if (control?.revision !== plan.control.revision || plan.control.sealed) confirmCancel(false);
    task = plan.task_id;
    control = plan.control;
    reload = refresh;
    panel.hidden = false;
    const state = control.state;
    panel.dataset.state = state;
    get("plan-control-state").textContent = control.sealed && state === "active" ? "已验收" : states[state] || state;
    const info = get("plan-control-detail");
    if (state === "cancelling") {
      const pending = plan.steps.filter(s => s.operation && !["succeeded","failed","blocked","cancelled"].includes(s.state));
      const targets = pending.map(s => [s.host, s.operation].join(" · ")).join("，");
      info.textContent = targets ? "等待原作业确认 · " + targets : "正在核对取消回执。";
    } else if (state === "active" && control.sealed) {
      info.textContent = "该计划已归档。可在对话中新建科研计划。";
    } else {
      info.textContent = state === "paused" ? "暂停期间停止派发新步骤，继续跟踪已启动的作业。" : "";
    }
    info.hidden = !info.textContent;
    const events = control.events || [];
    const rows = events.map(entry => {
      const row = document.createElement("li");
      const action = document.createElement("strong");
      action.textContent = actions[entry.action] || entry.action;
      row.append(action);
      if (Number.isFinite(entry.at_ms)) {
        const time = document.createElement("time");
        time.textContent = new Date(entry.at_ms).toLocaleString("zh-CN", {hour12:false});
        row.append(time);
      }
      if (entry.text) {
        const description = document.createElement("p");
        description.textContent = entry.text;
        description.translate = false;
        row.append(description);
      }
      return row;
    });
    get("plan-audit-events").replaceChildren(...rows);
    get("plan-audit").hidden = !events.length;
    enable();
  }
  async function submit(action, text = "") {
    if (busy || !task) return;
    const current = ++generation;
    const revision = control.revision;
    if (!retry || retry.action !== action || retry.text !== text || retry.expectedRevision !== revision) {
      retry = {taskId:task, expectedRevision:revision, action, text, requestId:crypto.randomUUID()};
    }
    busy = true;
    error.hidden = true;
    enable();
    try {
      await window.__TAURI__.core.invoke("control_research_plan", retry);
      document.dispatchEvent(new Event("kagent:research-overview-invalidated"));
      if (current !== generation) return;
      retry = null;
      if (action === "supplement") {
        note.value = "";
        get("plan-note-box").open = false;
      }
      confirmCancel(false);
      await reload();
    } catch (reason) {
      if (current !== generation) return;
      error.textContent = String(reason);
      error.hidden = false;
      await reload();
    } finally {
      if (current === generation) { busy = false; enable(); }
    }
  }
  get("plan-pause").onclick = () => submit("pause");
  get("plan-resume").onclick = () => submit("resume");
  get("plan-cancel").onclick = () => { confirmCancel(true); get("plan-cancel-back").focus(); };
  get("plan-cancel-back").onclick = () => { confirmCancel(false); get("plan-cancel").focus(); };
  get("plan-cancel-confirm").onclick = () => submit("cancel");
  note.oninput = () => {
    note.setCustomValidity(new TextEncoder().encode(note.value.trim()).length > 1024 ? "补充要求最多 1024 个 UTF-8 字节。" : "");
    enable();
  };
  get("plan-note-form").onsubmit = event => {
    event.preventDefault();
    if (!get("plan-note-send").disabled && note.validity.valid) submit("supplement", note.value.trim());
  };
  window.OmicFlowIntervention = {hide, show};
})();
