"use strict";

(() => {
  const button = document.getElementById("plan-export");
  const result = document.getElementById("plan-export-result");
  const pending = new Set();
  const currentProject = () => history.state?.project?.path;
  let taskId;
  let project;

  function note(message, error = false) {
    result.textContent = message;
    result.hidden = !message;
    result.classList.toggle("error", error);
  }

  function hide() {
    taskId = project = null;
    button.hidden = true;
    note("");
  }

  function enable() {
    const writing = pending.has(taskId);
    button.disabled = writing || !project || currentProject() !== project;
    button.textContent = writing ? "正在导出…" : "导出研究报告";
  }

  function show(plan) {
    if (plan.task_id !== taskId || project !== plan.project) hide();
    taskId = plan.task_id;
    project = plan.project;
    if (currentProject() !== project) note("打开此计划所属项目后可导出报告。");
    button.hidden = false;
    enable();
  }

  button.onclick = async () => {
    if (button.disabled || !taskId || project !== currentProject()) return;
    const id = taskId;
    const path = project;
    const sessionId = window.KagentChat.sessionId;
    const samePlan = () => taskId === id && project === path && currentProject() === path;
    const visible = () => samePlan() && window.KagentChat.sessionId === sessionId;
    pending.add(id);
    enable();
    note("");
    try {
      const receipt = await window.__TAURI__.core.invoke("export_research_report", {taskId:id, projectPath:path, sessionId});
      if (visible()) {
        note("报告已保存 · " + receipt.path);
        if (receipt.evidence_path) result.append(document.createElement("br"), "离线证据包 · " + receipt.evidence_path);
      }
      document.dispatchEvent(new Event("kagent:research-overview-invalidated"));
    } catch (error) {
      if (visible()) note("导出失败 · " + error, true);
    } finally {
      pending.delete(id);
      if (samePlan()) enable();
    }
  };
  document.addEventListener("kagent:chat-session-changed", () => note(""));
  window.OmicFlowReportExport = {show, hide};
})();
