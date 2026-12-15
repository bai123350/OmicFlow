"use strict";

(() => {
  const interruptions = {
    checkpoint:"已保存检索进度",
    iteration_limit:"已达到运行上限",
    search_page_limit:"已达到检索范围上限",
    insufficient_evidence:"可用于综述的证据不足",
    tool_error:"检索失败",
    model_error:"整理结果失败",
    user_stopped:"调研已按要求停止",
  };
  const outcomes = {succeeded:"已返回结果", no_results:"未找到匹配资料", failed:"检索失败", stopped:"已停止"};
  const states = {running:"运行中", unconfirmed:"等待回执", succeeded:"已完成", no_results:"未找到匹配资料", failed:"失败", interrupted:"状态待确认", stopped:"已停止"};
  const outputView = window.KagentExecutionOutput;
  const subscriptions = new Map();
  const stop = document.getElementById("chat-stop");
  const send = document.getElementById("chat-send");
  const stopStatus = document.getElementById("chat-stop-status");
  let active;

  function syncControl() {
    const sameProject = active && document.body.dataset.view === "workspace" &&
      (history.state?.project?.path ?? null) === active.projectPath;
    const available = Boolean(sameProject && active.canStop);
    if (!available && document.activeElement === stop) {
      document.getElementById("chat-question").focus({preventScroll:true});
    }
    stop.hidden = !available;
    send.hidden = available;
    stop.setAttribute("aria-disabled", String(!available || Boolean(active?.stopping)));
    stopStatus.textContent = (sameProject && active.message) || "";
  }

  function controlEvent({payload}) {
    if (!active?.id || active.id !== payload?.request_id || typeof payload.can_stop !== "boolean" || active.closed) return;
    active.canStop = payload.can_stop;
    active.closed = !payload.can_stop;
    if (!active.canStop && !active.stopping) active.message = "";
    syncControl();
  }

  stop.addEventListener("click", async () => {
    const run = active;
    if (!run?.canStop || run.stopping || stop.hidden) return;
    run.stopping = true;
    run.message = "正在停止调研…";
    syncControl();
    try {
      const accepted = await window.__TAURI__.core.invoke("stop_automatic_research", {requestId:run.id});
      if (active !== run || accepted) return;
      run.closed = true;
      run.canStop = false;
      run.message = "正在等候本次调研的回执…";
      syncControl();
    } catch (error) {
      if (active !== run || !run.canStop) return;
      run.stopping = false;
      run.message = "未能停止调研 · " + error;
      syncControl();
    }
  });
  document.addEventListener("kagent:workspace-left", syncControl);
  document.addEventListener("kagent:project-opened", syncControl);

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
    const view = {panel, title, time, list, message, rows:new Map(), disclosureChanged:false};
    if (live) panel.addEventListener("click", event => {
      if (event.target.closest("summary")) view.disclosureChanged = true;
    });
    return view;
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

  function renderDispatch(row, step) {
    const call = step.dispatch;
    if (!call) {
      row.exchange?.remove();
      row.exchange = null;
      row.output.hidden = false;
      return;
    }
    const flow = call.workflow;
    const sender = flow ? "工作流编排器" : "用户";
    const recipient = call.specialist?.name || flow?.title || "专业助手";
    const summary = [flow?.title, call.specialist?.name].filter(Boolean).join(" · ");
    row.label.textContent = summary || step.label;
    const success = step.state === "succeeded" && typeof call.reply === "string";
    row.output.hidden = success;
    if (row.exchange && row.exchange.dataset.state === step.state) return;
    const panel = element("div", "agent-dispatch");
    panel.dataset.state = step.state;
    panel.translate = false;
    const duration = Number.isSafeInteger(step.finished_ms) && Number.isSafeInteger(step.started_ms)
      ? (step.finished_ms - step.started_ms) + " ms" : "";
    const metadata = [flow?.name, flow?.step_id, step.label, duration].filter(Boolean);
    panel.append(element("div", "dispatch-meta", metadata.join(" · ")),
      element("strong", "dispatch-route", sender + " → " + recipient),
      element("div", "dispatch-meta", flow ? "材料取自本轮用户消息" : "问题见本轮用户消息"));
    if (flow?.goal) panel.append(element("p", "dispatch-goal", flow.goal));
    panel.append(element("pre", "dispatch-body", call.instructions));
    for (const input of flow?.predecessor_outputs || []) {
      const source = element("details", "dispatch-input");
      source.append(element("summary", "", "前置步骤 · " + input.step_id + (input.excerpted ? " · 仅传递节选" : " · 全文")),
        element("pre", "dispatch-body", input.answer));
      panel.append(source);
    }
    if (success) panel.append(element("strong", "dispatch-route", recipient + " → " + sender),
      element("pre", "dispatch-body", call.reply));
    else if (step.state !== "running") panel.append(element("div", "dispatch-meta", "未取得可用回复"));
    if (row.exchange) {
      const old = row.exchange.querySelectorAll("details");
      panel.querySelectorAll("details").forEach((node, index) => node.open = Boolean(old[index]?.open));
      row.exchange.replaceWith(panel);
    } else row.output.before(panel);
    row.exchange = panel;
  }

  function renderSteps(view, steps, live, tool) {
    const ids = new Set();
    let previous = null;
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
        const next = previous ? previous.nextElementSibling : view.list.firstElementChild;
        view.list.insertBefore(details, next);
        row = {details, label, status, output};
        view.rows.set(id, row);
      }
      previous = row.details;
      const source = outputView.sourceOf(entry.source, entry.label, tool);
      const state = outputView.stateOf(entry, source, tool);
      row.details.dataset.source = source;
      row.details.dataset.state = state;
      if (row.label.textContent !== entry.label) row.label.textContent = entry.label;
      const status = entry.result || states[state];
      if (row.status.textContent !== status) row.status.textContent = status;
      const awaitingOutput = entry.state === "running" || entry.state === "unconfirmed";
      const output = entry.output || (awaitingOutput ? "等待输出…" : "此步骤没有附加输出。");
      outputView.render(row.output, output, source, state);
      renderDispatch(row, entry);
    }
    for (const [id, row] of view.rows) {
      if (ids.has(id)) continue;
      row.details.remove();
      view.rows.delete(id);
    }
  }

  function followOutput(view, render) {
    const log = view.panel.closest("#chat-log");
    const following = log && log.scrollTop + log.clientHeight >= log.scrollHeight - 3;
    render();
    if (following) log.scrollTop = log.scrollHeight;
  }

  function update(view, steps, live, tool) {
    followOutput(view, () => renderSteps(view, steps, live, tool));
  }

  function publishResearchRun() {
    const detail = active?.id ? {
      id:active.id,
      title:active.title,
      sessionId:active.sessionId,
      projectPath:active.projectPath,
      message:active.view.message.textContent,
      steps:(active.trace?.steps ?? active.progressSteps).slice(-12).map(({id, label, state, result}) => ({id, label, state, result})),
    } : null;
    document.dispatchEvent(new CustomEvent("kagent:research-live", {detail}));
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
    note(active.view, payload.omitted_steps ? "部分步骤已省略" : "");
    publishResearchRun();
    document.dispatchEvent(new Event("kagent:console-updated"));
  }

  function progressEvent({payload}) {
    if (!active?.id || active.trace || payload?.request_id !== active.id) return;
    const {view, progressSteps} = active;
    const previous = progressSteps.at(-1);
    if (payload.phase === "searching") {
      const label = payload.tool || "正在检索资料";
      if (previous?.state === "running" && previous.label === label) return;
      if (previous?.state === "running") previous.state = "unconfirmed";
      progressSteps.push({id:"search-" + (progressSteps.length + 1), source:"research", label, state:"running"});
      update(view, progressSteps, true);
      note(view, "");
    } else if (payload.phase === "thinking") {
      if (previous?.state === "running") {
        previous.state = "unconfirmed";
        update(view, progressSteps, true);
      }
      note(view, previous ? "正在整理结果" : "正在分析请求");
    }
    publishResearchRun();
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
    const pending = [subscribe("agent-run-trace", traceEvent), subscribe("agent-run-progress", progressEvent),
      subscribe("agent-run-control", controlEvent), subscribe("agent-run-database-searches", databaseEvent)].filter(Boolean);
    return pending.length ? Promise.all(pending) : null;
  }

  function legacySteps(turn) {
    if (turn.agent_run?.stop_reason === "checkpoint") return [];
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

  const validCount = value => Number.isSafeInteger(value) && value >= 0;

  function searchBatches(row, running) {
    if (!Array.isArray(row.batches) || !row.batches.length) return null;
    const details = element("details", "database-search-batches");
    details.dataset.search = row.kind + ":" + row.database;
    const list = element("div", "agent-trace-output");
    if (validCount(row.omitted_batches) && row.omitted_batches) {
      list.append(element("p", "", "已省略 " + row.omitted_batches + " 条早期记录"));
    }
    let count = 0;
    for (const batch of row.batches) {
      if (!validCount(batch?.page) || !batch.page || typeof batch.query !== "string" || !batch.query) continue;
      let status;
      if (batch.status === "succeeded" && validCount(batch.returned)) status = "返回 " + batch.returned + " 条";
      else if (batch.status === "cached" && validCount(batch.added)) status = "缓存补入 " + batch.added + " 条";
      else if (batch.status === "failed") status = states.failed;
      else if (batch.status === "pending" && running) status = "正在检索";
      else status = states.interrupted;
      const line = element("div", "database-search-line");
      line.append(element("strong", "", "第 " + batch.page + " 页"), element("span", "", status));
      const query = element("p", "", batch.query);
      query.translate = false;
      list.append(line, query);
      for (const note of [batch.filters, batch.reason]) {
        if (typeof note === "string" && note.trim()) list.append(element("p", "", note));
      }
      count++;
    }
    if (!count) return null;
    details.append(element("summary", "agent-trace-action", "检索明细 · " + count + " 条"), list);
    return details;
  }

  function databaseReceipt(activity, phase = "complete") {
    const searches = activity?.database_searches;
    if (!Array.isArray(searches)) return null;
    const statuses = {planned:"待执行", succeeded:phase === "complete" ? "已完成" : "已返回", failed:"失败", skipped:"已跳过"};
    const current = phase === "complete" ? null : activity.active_search;
    const currentStatus = phase === "interrupted" ? states.interrupted : "正在检索";
    const panel = element("section", "database-searches");
    for (const [kind, title] of [["topic", "主题检索"], ["citations", "引文追踪"]]) {
      const rows = searches.filter(row => row?.kind === kind && typeof row.label === "string" && row.label.trim()
        && typeof row.database === "string" && row.database && Object.hasOwn(statuses, row.status));
      if (!rows.length) continue;
      const group = element("div", "database-search-group");
      const knownPages = rows.every(row => !row.partial_history && validCount(row.pages_read));
      const returned = rows.filter(row => row.pages_read > 0).length;
      const list = element("ul", "");
      group.append(element("h5", "", knownPages ? `${title} · ${returned}/${rows.length} 库已返回` : title), list);
      for (const row of rows) {
        const item = element("li", "");
        const line = element("div", "database-search-line");
        const label = element("strong", "", row.label);
        label.translate = false;
        const isCurrent = current?.database === row.database && current.kind === kind;
        item.dataset.state = isCurrent ? phase : row.status;
        line.append(label, element("span", "database-search-status", isCurrent ? currentStatus : statuses[row.status]));
        if (phase === "complete" || row.partial_history || row.pages_read || row.returned || row.added) {
          for (const [key, format] of [
            ["pages_read", n => n + " 页"], ["returned", n => "返回 " + n + " 条"], ["added", n => "去重新增 " + n + " 条"],
          ]) {
            if (validCount(row[key])) line.append(element("span", "", format(row[key])));
          }
        }
        item.append(line);
        if (row.partial_history) item.append(element("p", "", "统计从恢复检索起"));
        if (typeof row.reason === "string" && row.reason.trim()) item.append(element("p", "", row.reason));
        const batches = searchBatches(row, isCurrent && phase === "running");
        if (batches) item.append(batches);
        list.append(item);
      }
      panel.append(group);
    }
    if (!panel.childElementCount) return null;
    panel.prepend(element("h4", "", "数据库检索记录（累计）"));
    return panel;
  }

  function setDatabases(view, panel) {
    let focus;
    if (panel && view.databases) {
      const previous = new Map([...view.databases.querySelectorAll("details[data-search]")].map(item => [item.dataset.search, item]));
      for (const item of panel.querySelectorAll("details[data-search]")) {
        const old = previous.get(item.dataset.search);
        if (!old) continue;
        item.open = old.open;
        if (old.contains(document.activeElement)) focus = item.querySelector("summary");
      }
    }
    view.databases?.remove();
    if (panel) view.list.before(panel);
    view.databases = panel;
    focus?.focus({preventScroll:true});
  }

  function databaseEvent({payload}) {
    if (!active?.id || payload?.request_id !== active.id || !Array.isArray(payload.database_searches) ||
        !Number.isSafeInteger(payload.revision) || payload.revision <= (active.databaseSnapshot?.revision ?? -1)) return;
    active.databaseSnapshot = payload;
    const view = active.view;
    followOutput(view, () => setDatabases(view, databaseReceipt(payload, "running")));
  }

  listen();
  window.KagentRun = {
    start(row) {
      const view = group(true);
      row.append(view.panel);
      note(view, "正在发送请求…");
      const started = performance.now();
      showTime(view, 0);
      active = {view, started, id:null, trace:null, progressSteps:[]};
      active.timer = setInterval(() => showTime(view, performance.now() - active.started), 1000);
    },
    begin(id, projectPath, sessionId, title) {
      active.id = id;
      active.projectPath = projectPath;
      active.sessionId = sessionId;
      active.title = title;
      publishResearchRun();
      return listen();
    },
    end() {
      if (active) clearInterval(active.timer);
      active = null;
      syncControl();
      publishResearchRun();
    },
    fail(reason) {
      if (!active) return;
      const {view, trace, started} = active;
      view.panel.className = "agent-run-receipt";
      view.title.textContent = "执行中断";
      if (active.databaseSnapshot) setDatabases(view, databaseReceipt(active.databaseSnapshot, "interrupted"));
      const steps = (trace?.steps || active.progressSteps).map(step => (step.state === "running" || step.state === "unconfirmed") ?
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
      const databases = turn.mode === "replay" ? null : databaseReceipt(turn.research_tool);
      const steps = trace?.steps?.length ? trace.steps : legacySteps(turn);
      const reason = interruptions[turn.agent_run?.stop_reason];
      if (!steps.length && !reason && !databases) return null;
      const view = live ? live.view : group(false);
      view.panel.className = "agent-run-receipt";
      view.title.textContent = "执行记录";
      setDatabases(view, databases);
      update(view, steps, false, turn.research_tool);
      const discussion = turn.mode === "model" && turn.action === "discuss" && !turn.research_tool &&
        !steps.some(step => step.dispatch) &&
        (!turn.agent_run || (turn.agent_run.stop_reason === "completed" && !turn.agent_run.tool_calls)) &&
        !trace?.omitted_steps && steps.every(step =>
          step.state === "succeeded" && outputView.sourceOf(step.source, step.label) === "model");
      if (discussion) {
        view.panel.dataset.discussion = "";
        if (!view.disclosureChanged) {
          view.panel.open = false;
          // For a single model call, opening the receipt should reveal its output directly.
          if (view.rows.size === 1) view.list.firstElementChild.open = true;
        }
      }
      const duplicateError = turn.agent_run?.stop_reason === "tool_error" && steps.some(step => step.state === "failed");
      const notes = [trace?.omitted_steps && "部分步骤已省略", !duplicateError && reason].filter(Boolean);
      note(view, notes.join(" · "));
      const run = turn.agent_run;
      if (run?.stop_reason === "iteration_limit" || run?.stop_reason === "search_page_limit") {
        const isPageLimit = run.stop_reason === "search_page_limit";
        const limit = isPageLimit ? run.max_search_pages : run.max_iterations;
        if (Number.isInteger(limit) && limit > 0) {
          view.message.append(`（本次 ${limit} ${isPageLimit ? "页" : "轮"}）`);
        }
        const settings = element("button", "agent-budget-settings", "调整运行预算");
        settings.type = "button";
        settings.addEventListener("click", () => window.KagentSettings.openRunBudget());
        view.message.append(settings);
      }
      showTime(view, trace?.elapsed_ms ?? (live ? performance.now() - live.started : undefined));
      return view.panel;
    },
  };
})();
