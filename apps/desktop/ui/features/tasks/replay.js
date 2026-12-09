"use strict";

(() => {
  const get = id => document.getElementById(id);
  const dialog = get("task-history");
  const items = get("task-history-items");
  const summary = get("task-history-summary");
  const previous = get("task-history-prev");
  const next = get("task-history-next");
  const composer = get("chat-form");
  function fitAboveComposer() {
    if (dialog.open) dialog.style.setProperty("--task-composer-top", composer.getBoundingClientRect().top + "px");
  }
  const layout = new ResizeObserver(fitAboveComposer);
  let task = null;
  let mixed = false;
  let sessionScoped = false;
  let timer;
  let page = 1;
  let listPage = 1;
  let request = 0;

  function element(tag, text) {
    const el = document.createElement(tag);
    el.textContent = text;
    return el;
  }

  function showList(data) {
    if (!data.tasks.length) {
      summary.textContent = page === 1 ? "还没有科研任务。" : "此页没有保留的任务。";
    } else {
      summary.textContent = "按创建时间从近到远排列。";
    }
    for (const run of data.tasks) {
      const button = element("button", "");
      button.type = "button";
      button.className = "task-list-item";
      const title = element("strong", run.topic || run.workdir || "多个工作目录");
      title.translate = !run.topic && !run.workdir;
      button.append(title, element("code", run.id));
      const counts = [`${run.host_count} 台服务器`, `${run.step_count} 步`, `成功 ${run.succeeded} / ${run.operation_count}`];
      if (run.failed) counts.push(`失败或受阻 ${run.failed}`);
      if (run.uncertain) counts.push(`待核对 ${run.uncertain}`);
      const caption = element("small", "");
      counts.forEach((count, index) => {
        if (index) caption.append(" · ");
        caption.append(count);
      });
      button.append(caption);
      button.addEventListener("click", () => openTask(run.id, Boolean(run.topic)));
      items.append(button);
    }
    return data.has_more;
  }

  function showReplay(data) {
    const lines = [`任务 ${data.task_id}`, `${data.phase} · ${data.steps} 步 · 已验收 ${data.accepted} / ${data.expected} 项 · 共 ${data.total_events} 条记录`];
    if (data.has_baseline) lines.push("旧版作业从升级时保存的状态开始回放。");
    if (data.issue || data.phase_note) lines.push(data.issue || data.phase_note);
    summary.textContent = lines.join("\n");
    const timeline = element("ol", "");
    timeline.className = "task-timeline";
    for (const entry of data.events) {
      const row = element("li", "");
      row.append(element("strong", `第 ${entry.step} 步 · ${entry.host} · ${entry.state}`));
      const at = entry.timestamp == null ? "原始时间未知" : new Date(entry.timestamp).toLocaleString("zh-CN", {hour12:false});
      const facts = [entry.source, at];
      if (entry.exit_code != null) facts.push(`退出码 ${entry.exit_code}`);
      row.append(element("small", facts.join(" · ")), element("code", `${entry.workdir} · ${entry.operation}`));
      timeline.append(row);
    }
    items.append(timeline);
    return data.page < data.pages;
  }

  function showPlan(data) {
    const goal = element("span", data.goal || data.topic);
    const project = element("span", data.project);
    goal.translate = project.translate = false;
    summary.replaceChildren(goal, "\n", data.phase, " · ", element("code", data.task_id), "\n", project);
    window.OmicFlowDecisions.show(data, () => load(true));
    window.OmicFlowIntervention.show(data, () => load(true));
    window.OmicFlowProvenance.show(data);
    window.OmicFlowComparison.show(data);
    window.OmicFlowVariants.show(data);
    window.OmicFlowReportExport.show(data);
    const labels = {literature:"本机书目检索", metrics:"远端实验指标", join:"汇总研究证据"};
    const states = {waiting:"等待", queued:"已排队", starting:"正在启动", running:"运行中",
      unknown:"待核对", succeeded:"已完成", failed:"失败", blocked:"受阻", cancelled:"已取消"};
    const timeline = element("ol", "");
    timeline.className = "task-timeline";
    for (const step of data.steps) {
      const row = element("li", "");
      row.append(element("strong", `第 ${step.ordinal} 步 · ${labels[step.kind] || step.kind} · ${states[step.state] || step.state}`));
      if (step.kind === "metrics") row.append(element("code", [step.host, step.workdir, step.operation].filter(Boolean).join(" · ")));
      if (step.dependencies.length) row.append(element("small", "依赖步骤 " + step.dependencies.join("、")));
      if (step.reason) row.append(element("small", step.reason));
      timeline.append(row);
    }
    items.append(timeline, element("h3", "研究回执"), window.KagentChat.literatureAnswer(
      data.report, new Set(data.source_urls), window.OmicFlowProvenance.reportLinks(data)));
  }

  async function load(background = false) {
    clearTimeout(timer);
    const version = ++request;
    get("task-history-title").textContent = mixed ? "跨节点研究计划" : task ? "任务执行记录" : "科研任务";
    get("task-history-back").hidden = !task;
    previous.disabled = next.disabled = get("task-history-reload").disabled = true;
    get("task-history-page").textContent = mixed ? "" : `第 ${page} 页`;
    for (const control of [previous, next]) control.hidden = mixed;
    if (!background) {
      get("task-history-scroll").scrollTop = 0;
      items.replaceChildren();
      summary.textContent = "正在读取任务记录…";
    }
    try {
      const data = mixed ? await window.__TAURI__.core.invoke("research_plan", {taskId:task}) : task
        ? await window.__TAURI__.core.invoke("task_replay", {taskId:task, page})
        : await window.__TAURI__.core.invoke("list_task_runs", {page});
      if (version !== request || !dialog.open) return;
      if (mixed) {
        items.replaceChildren();
        showPlan(data);
        const managed = data.decision && data.decision.model.provider !== "local";
        const deciding = managed && ["ready","thinking","waiting_evidence","needs_clarification"].includes(data.decision.status);
        const running = data.steps.some(step => (!managed || data.decision.approved.includes(step.ordinal)) &&
          !["succeeded","failed","blocked","cancelled"].includes(step.state));
        if (data.control?.state === "cancelling" || (data.control?.state !== "cancelled" && (deciding || running))) {
          timer = setTimeout(() => { if (dialog.open) load(true); }, 4000);
        }
        return;
      }
      const more = task ? showReplay(data) : showList(data);
      next.disabled = !more;
      if (task) get("task-history-page").textContent = `第 ${page} / ${data.pages} 页`;
    } catch (err) {
      if (version === request && dialog.open) summary.textContent = `无法读取任务记录 · ${err}`;
    } finally {
      if (version === request) {
        previous.disabled = page <= 1;
        get("task-history-reload").disabled = false;
      }
    }
  }

  function hidePlan() {
    window.OmicFlowDecisions.hide();
    window.OmicFlowIntervention.hide();
    window.OmicFlowProvenance.hide();
    window.OmicFlowComparison.hide();
    window.OmicFlowVariants.hide();
    window.OmicFlowReportExport.hide();
  }
  function openTask(id, isPlan = false, {scopeToSession = false} = {}) {
    hidePlan();
    if (dialog.open && !task) listPage = page;
    else if (!dialog.open) listPage = 1;
    task = id;
    mixed = isPlan;
    sessionScoped = scopeToSession;
    page = id ? 1 : listPage;
    if (!dialog.open) {
      dialog.show();
      layout.observe(composer);
      window.addEventListener("resize", fitAboveComposer);
      fitAboveComposer();
    }
    load();
  }

  get("open-task-history").addEventListener("click", () => openTask(null));
  get("task-history-back").addEventListener("click", () => openTask(null));
  get("task-history-reload").addEventListener("click", () => load());
  previous.addEventListener("click", () => { page--; load(); });
  next.addEventListener("click", () => { page++; load(); });
  get("task-history-close").addEventListener("click", () => dialog.close());
  dialog.addEventListener("keydown", event => {
    if (event.key === "Escape" && !event.defaultPrevented) { event.preventDefault(); dialog.close(); }
  });
  dialog.addEventListener("close", () => {
    if (dialog.open) return;
    ++request;
    clearTimeout(timer);
    layout.disconnect();
    window.removeEventListener("resize", fitAboveComposer);
    hidePlan();
  });
  function leave() { if (dialog.open) dialog.close(); }
  document.addEventListener("kagent:task-receipt", () => { if (dialog.open && mixed) load(true); });
  document.addEventListener("kagent:workspace-left", leave);
  document.addEventListener("kagent:project-opened", leave);
  document.addEventListener("kagent:chat-session-changed", () => { if (sessionScoped) leave(); });
  window.OmicFlowTasks = {open:openTask};
})();
