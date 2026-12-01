"use strict";

(() => {
  const reasons = {
    completed:"已完成",
    iteration_limit:"达到迭代上限",
    search_page_limit:"达到检索页数上限",
    evidence_exhausted:"可用书目已读完",
    tool_error:"检索工具出错",
    model_error:"模型决策出错",
    local_only:"本地单次检索",
  };
  const phases = {thinking:"模型决策中", searching:"正在检索"};
  let active;
  let subscribed = false;
  let listening;

  function details(iterations, run) {
    const calls = run.max_search_pages == null
      ? `工具调用 ${run.tool_calls} 次`
      : `检索请求 ${run.tool_calls} / ${run.max_search_pages} 页`;
    const parts = [`模型决策 ${iterations} / ${run.max_iterations} 轮`, calls];
    if (run.max_context_sources != null) parts.push(`每轮上下文最多 ${run.max_context_sources} 条书目`);
    return parts.join(" · ");
  }
  function progress({payload}) {
    if (!active || payload?.request_id !== active.id || !Object.hasOwn(phases, payload.phase)) return;
    const log = active.row.parentElement;
    const following = log && log.scrollTop + log.clientHeight >= log.scrollHeight - 2;
    let line = active.row.querySelector(".agent-run-progress");
    if (!line) {
      line = document.createElement("p");
      line.className = "agent-run-progress";
      line.setAttribute("role", "status");
      active.row.append(line);
    }
    const tool = payload.phase === "searching" && payload.tool ? ` ${payload.tool}` : "";
    line.textContent = phases[payload.phase] + tool + " · " + details(payload.iteration, payload);
    if (following) log.scrollTop = log.scrollHeight;
  }
  function listen() {
    if (!listening) {
      listening = window.__TAURI__.event.listen("agent-run-progress", progress).then(() => {
        subscribed = true;
      }).catch(() => {
        listening = null;
        if (active) {
          const notice = document.createElement("p");
          notice.className = "agent-run-progress";
          notice.textContent = "实时进度暂不可用，任务结束后可查看运行记录。";
          notice.setAttribute("role", "status");
          active.row.append(notice);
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
    receipt(run) {
      const line = document.createElement("p");
      line.className = "agent-run-receipt";
      const label = document.createElement("strong");
      label.textContent = reasons[run.stop_reason] || run.stop_reason;
      line.append(label, document.createTextNode(details(run.iterations, run)));
      return line;
    },
  };
})();
