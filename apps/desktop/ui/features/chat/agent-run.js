"use strict";

(() => {
  const interruptions = {
    iteration_limit:"已达到运行上限",
    search_page_limit:"已达到检索范围上限",
    tool_error:"检索失败",
    model_error:"整理结果失败",
  };
  const outcomes = {succeeded:"已返回结果", no_results:"未找到匹配资料", failed:"检索失败"};
  let active;
  let subscribed = false;
  let listening;

  function step(label, state, result) {
    const line = document.createElement("p");
    line.className = "agent-run-step";
    line.dataset.state = state;
    const title = document.createElement("span");
    title.textContent = label;
    line.append(title);
    if (result) {
      const status = document.createElement("span");
      status.className = "agent-run-result";
      status.textContent = result;
      line.append(status);
    }
    return line;
  }
  function showProgress(...steps) {
    let panel = active.row.querySelector(".agent-run-progress");
    if (!panel) {
      panel = document.createElement("div");
      panel.className = "agent-run-progress";
      panel.setAttribute("role", "status");
      active.row.append(panel);
    }
    panel.replaceChildren(...steps);
  }
  function progress({payload}) {
    if (!active || payload?.request_id !== active.id) return;
    const log = active.row.parentElement;
    const following = log && log.scrollTop + log.clientHeight >= log.scrollHeight - 2;
    if (payload.phase === "searching") {
      active.tool = payload.tool || "检索资料";
      showProgress(payload.tool ? step(active.tool, "running", "检索中") : step("正在检索资料", "running"));
    } else if (payload.phase === "thinking") {
      if (active.tool) {
        showProgress(step(active.tool, "succeeded", "已返回"), step("正在整理结果", "running"));
      } else {
        showProgress(step("正在分析请求", "running"));
      }
    }
    if (following) log.scrollTop = log.scrollHeight;
  }
  function listen() {
    if (!listening) {
      listening = window.__TAURI__.event.listen("agent-run-progress", progress).then(() => {
        subscribed = true;
      }).catch(() => {
        listening = null;
        if (active) {
          showProgress(step("实时进度暂不可用", "stopped"));
        }
      });
    }
    return listening;
  }
  listen();
  window.KagentRun = {
    begin(id, row) {
      active = {id, row};
      // Subscribe before issuing the native command so the first phase is visible.
      return subscribed ? null : listen();
    },
    end() { active = null; },
    receipt(run, tool) {
      const steps = [];
      const result = tool?.label && Object.hasOwn(outcomes, tool.status) ? outcomes[tool.status] : null;
      if (result) steps.push(step(tool.label, tool.status, result));
      const reason = run?.stop_reason;
      const toolErrorShown = result && tool.status === "failed" && reason === "tool_error";
      if (Object.hasOwn(interruptions, reason) && !toolErrorShown) {
        const failed = reason === "tool_error" || reason === "model_error";
        steps.push(step(interruptions[reason], failed ? "failed" : "stopped"));
      }
      if (!steps.length) return null;
      const panel = document.createElement("div");
      panel.className = "agent-run-receipt";
      panel.append(...steps);
      return panel;
    },
  };
})();
