"use strict";

(() => {
  const get = id => document.getElementById(id);
  const dialog = get("task-history");
  const items = get("task-history-items");
  const summary = get("task-history-summary");
  const previous = get("task-history-prev");
  const next = get("task-history-next");
  let task = null;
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
      summary.textContent = page === 1 ? "还没有已派发的远端任务。" : "此页没有保留的任务。";
    } else {
      summary.textContent = "本机保存的远端任务，按创建时间从近到远排列。";
    }
    for (const run of data.tasks) {
      const button = element("button", "");
      button.type = "button";
      button.className = "task-list-item";
      button.append(element("strong", run.workdir || "多个工作目录"), element("code", run.id));
      const counts = [`${run.host_count} 台服务器`, `${run.step_count} 步`, `成功 ${run.succeeded} / ${run.operation_count}`];
      if (run.failed) counts.push(`失败或受阻 ${run.failed}`);
      if (run.uncertain) counts.push(`待核对 ${run.uncertain}`);
      button.append(element("small", counts.join(" · ")));
      button.addEventListener("click", () => openTask(run.id));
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

  async function load() {
    const version = ++request;
    get("task-history-title").textContent = task ? "任务执行记录" : "远端任务";
    get("task-history-back").hidden = !task;
    previous.disabled = next.disabled = get("task-history-reload").disabled = true;
    get("task-history-page").textContent = `第 ${page} 页`;
    get("task-history-scroll").scrollTop = 0;
    items.replaceChildren();
    summary.textContent = "正在读取任务记录…";
    try {
      const data = task
        ? await window.__TAURI__.core.invoke("task_replay", {taskId:task, page})
        : await window.__TAURI__.core.invoke("list_task_runs", {page});
      if (version !== request || !dialog.open) return;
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

  function openTask(id) {
    if (dialog.open && !task) listPage = page;
    else if (!dialog.open) listPage = 1;
    task = id;
    page = id ? 1 : listPage;
    if (!dialog.open) dialog.showModal();
    load();
  }

  get("open-task-history").addEventListener("click", () => openTask(null));
  get("task-history-back").addEventListener("click", () => openTask(null));
  get("task-history-reload").addEventListener("click", load);
  previous.addEventListener("click", () => { page--; load(); });
  next.addEventListener("click", () => { page++; load(); });
  get("task-history-close").addEventListener("click", () => dialog.close());
  function leave() { if (dialog.open) dialog.close(); }
  document.addEventListener("kagent:workspace-left", leave);
  document.addEventListener("kagent:project-opened", leave);
  window.OmicFlowTasks = {open:openTask};
})();
