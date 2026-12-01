"use strict";

(() => {
  const interruptions = {
    iteration_limit:"已达到运行上限",
    search_page_limit:"已达到检索范围上限",
    tool_error:"检索失败",
    model_error:"整理结果失败",
  };
  const outcomes = {succeeded:"已返回结果", no_results:"未找到匹配资料", failed:"检索失败"};
  const states = {running:"运行中", succeeded:"已完成", no_results:"未找到匹配资料", failed:"失败", interrupted:"状态待确认"};
  const outputView = window.KagentExecutionOutput;
  const subscriptions = new Map();
  let active;

  function element(tag, className, text = "") {
    const node = document.createElement(tag);
    node.className = className;
    node.textContent = text;
    return node;
  }

  function group(live) {
    const panel = element("details", live ? "agent-run-progress" : "agent-run-receipt");
    panel.open = true;
    const summary = element("summary", "agent-trace-summary");
    const title = element("span", "agent-trace-title", live ? "正在执行" : "执行记录");
    const time = element("span", "agent-trace-time");
    const list = element("div", "agent-trace-steps");
    const message = element("p", "agent-trace-message");
    message.hidden = true;
    summary.append(title, time);
    panel.append(summary, list, message);
    return {panel, title, time, list, message, rows:new Map()};
  }

  function showTime(view, milliseconds) {
    if (!Number.isFinite(milliseconds)) return;
    const seconds = Math.max(0, Math.floor(milliseconds / 1000));
    const duration = seconds < 60 ? seconds + " 秒" :
      Math.floor(seconds / 60) + " 分 " + String(seconds % 60).padStart(2, "0") + " 秒";
    const text = "用时 " + duration;
    if (view.time.textContent !== text) view.time.textContent = text;
  }

  function note(view, message) {
    view.message.hidden = !message;
    if (view.message.textContent !== message) view.message.textContent = message;
  }

  function renderSteps(view, steps, live, tool) {
    const ids = new Set();
    for (const entry of steps) {
      if (entry.id == null || !entry.label || !Object.hasOwn(states, entry.state)) continue;
      const id = String(entry.id);
      ids.add(id);
      let row = view.rows.get(id);
      if (!row) {
        const details = element("details", "agent-trace-step");
        details.dataset.stepId = id;
        details.open = live && entry.state === "running";
        const summary = element("summary", "agent-trace-action");
        const label = element("span", "agent-trace-label");
        const status = element("span", "agent-trace-state");
        const output = element("pre", "agent-trace-output");
        summary.append(label, status);
        details.append(summary, output);
        view.list.append(details);
        row = {details, label, status, output};
        view.rows.set(id, row);
      }
      const source = outputView.sourceOf(entry.source, entry.label, tool);
      const state = outputView.stateOf(entry, source, tool);
      row.details.dataset.source = source;
      row.details.dataset.state = state;
      if (row.label.textContent !== entry.label) row.label.textContent = entry.label;
      const status = entry.result || states[state];
      if (row.status.textContent !== status) row.status.textContent = status;
      const output = entry.output || (entry.state === "running" ? "等待输出…" : "此步骤没有附加输出。");
      outputView.render(row.output, output, source, state);
    }
    for (const [id, row] of view.rows) {
      if (ids.has(id)) continue;
      row.details.remove();
      view.rows.delete(id);
    }
  }

  function update(view, steps, live, tool) {
    const log = view.panel.closest("#chat-log");
    const following = log && log.scrollTop + log.clientHeight >= log.scrollHeight - 3;
    renderSteps(view, steps, live, tool);
    if (following) log.scrollTop = log.scrollHeight;
  }

  function traceEvent({payload}) {
    if (!active?.id || payload?.request_id !== active.id || !Array.isArray(payload.steps)) return;
    if (active.trace && payload.elapsed_ms < active.trace.elapsed_ms) return;
    active.trace = payload;
    if (Number.isFinite(payload.elapsed_ms)) {
      active.started = Math.min(active.started, performance.now() - payload.elapsed_ms);
      showTime(active.view, performance.now() - active.started);
    }
    update(active.view, payload.steps, true);
    note(active.view, payload.omitted_steps ? "较早的步骤已省略" : "");
    document.dispatchEvent(new Event("kagent:console-updated"));
  }

  function progressEvent({payload}) {
    if (!active?.id || active.trace || payload?.request_id !== active.id) return;
    const view = active.view;
    if (payload.phase === "searching") {
      active.tool = payload.tool || "正在检索资料";
      active.progressSteps = [{id:"search", source:"research", label:active.tool, state:"running", result:"检索中"}];
      update(view, active.progressSteps, true);
      note(view, "");
    } else if (payload.phase === "thinking") {
      if (active.tool) {
        active.progressSteps = [{id:"search", source:"research", label:active.tool, state:"succeeded", result:"已返回"}];
        update(view, active.progressSteps, true);
      }
      note(view, active.tool ? "正在整理结果" : "正在分析请求");
    }
  }

  function subscribe(name, callback) {
    let pending = subscriptions.get(name);
    if (pending === true) return null;
    if (!pending) {
      pending = window.__TAURI__.event.listen(name, callback).then(() => {
        subscriptions.set(name, true);
      }).catch(() => {
        subscriptions.delete(name);
        if (active && !active.trace) note(active.view, "实时进度暂不可用");
      });
      subscriptions.set(name, pending);
    }
    return pending;
  }
  function listen() {
    const pending = [subscribe("agent-run-trace", traceEvent), subscribe("agent-run-progress", progressEvent)].filter(Boolean);
    return pending.length ? Promise.all(pending) : null;
  }

  function legacySteps(turn) {
    const tool = turn.research_tool;
    if (tool?.label && Object.hasOwn(outcomes, tool.status)) {
      return [{id:"search", source:"research", label:tool.label, state:tool.status,
        result:outcomes[tool.status], output:turn.answer}];
    }
    if (turn.mode === "model") {
      return [{id:"model", source:"model", label:"模型回复", state:turn.agent_run?.stop_reason === "model_error" ? "failed" : "succeeded",
        output:turn.answer}];
    }
    return [];
  }

  listen();
  window.KagentRun = {
    start(row) {
      const view = group(true);
      row.append(view.panel);
      note(view, "正在发送请求…");
      const started = performance.now();
      showTime(view, 0);
      active = {view, started, id:null, trace:null, tool:null, progressSteps:[]};
      active.timer = setInterval(() => showTime(view, performance.now() - active.started), 1000);
    },
    begin(id) {
      active.id = id;
      return listen();
    },
    end() {
      if (active) clearInterval(active.timer);
      active = null;
    },
    fail(reason) {
      if (!active) return;
      const {view, trace, started} = active;
      view.panel.className = "agent-run-receipt";
      view.title.textContent = "执行中断";
      const steps = (trace?.steps || active.progressSteps).map(step => step.state === "running" ?
        {...step, state:"interrupted", result:states.interrupted} : step);
      const message = String(reason);
      let error = steps.findLast(step => step.state === "failed" && step.output?.includes(message));
      if (!error) {
        error = {id:"send-error", label:"请求失败", state:"failed", output:message};
        steps.push(error);
      }
      update(view, steps, false);
      view.rows.get(String(error.id)).details.open = true;
      showTime(view, performance.now() - started);
      note(view, "");
    },
    receipt(turn, finishLive = false) {
      const live = finishLive && active;
      const trace = turn.execution_trace || live?.trace;
      if (turn.mode === "replay" && !trace?.steps?.length) return null;
      const steps = trace?.steps?.length ? trace.steps : legacySteps(turn);
      const reason = interruptions[turn.agent_run?.stop_reason];
      if (!steps.length && !reason) return null;
      const view = live ? live.view : group(false);
      view.panel.className = "agent-run-receipt";
      view.title.textContent = "执行记录";
      update(view, steps, false, turn.research_tool);
      const duplicateError = turn.agent_run?.stop_reason === "tool_error" && steps.some(step => step.state === "failed");
      const notes = [trace?.omitted_steps && "较早的步骤已省略", !duplicateError && reason].filter(Boolean);
      note(view, notes.join(" · "));
      showTime(view, trace?.elapsed_ms ?? (live ? performance.now() - live.started : undefined));
      return view.panel;
    },
  };
})();
