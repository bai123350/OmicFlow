"use strict";

(() => {
  const directory = document.getElementById("local-directory");
  const output = document.getElementById("local-output");
  const empty = output.querySelector(".local-output-empty");
  const status = document.getElementById("local-terminal-status");
  const pwd = document.getElementById("local-pwd");
  const list = document.getElementById("local-list");
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  const pending = new Set();
  const states = {running:"执行中", succeeded:"完成", no_results:"未找到匹配资料", stopped:"已停止", failed:"失败"};
  const prompts = {powershell:"PS>", research:"[科研工具]", model:"[模型]", skill:"[技能]", local:"[本机]"};
  let view;

  function setStatus(value) {
    if (status.textContent !== value) {
      status.textContent = value;
      status.title = value;
    }
  }

  function controls() {
    pwd.disabled = list.disabled = !view || pending.has(view.path);
  }

  function createOperation(entry, open) {
    const details = document.createElement("details");
    details.className = "local-operation";
    details.dataset.operationId = entry.id;
    details.dataset.source = entry.source;
    details.open = open;
    const summary = document.createElement("summary");
    const command = document.createElement("code");
    command.className = "local-operation-command";
    const prompt = prompts[entry.source] || "[操作]";
    command.textContent = command.title = `${prompt} ${entry.command}`;
    const state = document.createElement("span");
    state.className = "local-operation-state";
    summary.append(command, state);
    const transcript = document.createElement("pre");
    transcript.className = "local-operation-output";
    details.append(summary, transcript);
    output.append(details);
    return {details, state, transcript};
  }

  function render(entries) {
    const atBottom = output.scrollTop + output.clientHeight >= output.scrollHeight - 4;
    const visibleIds = new Set();
    entries.forEach((entry, index) => {
      visibleIds.add(entry.id);
      let row = view.operations.get(entry.id);
      if (!row) {
        row = createOperation(entry, !view.initial || entry.state === "running" || index === entries.length - 1);
        view.operations.set(entry.id, row);
      }
      if (row.details.dataset.state !== entry.state) {
        row.details.dataset.state = entry.state;
        row.state.textContent = states[entry.state];
      }
      const text = entry.output || (entry.state === "running" ? "等待输出…" : "无输出");
      window.KagentExecutionOutput.render(row.transcript, text, entry.source, entry.state);
    });
    for (const [id, row] of view.operations) {
      if (visibleIds.has(id)) continue;
      row.details.remove();
      view.operations.delete(id);
    }
    empty.hidden = entries.length > 0;
    if (atBottom) output.scrollTop = output.scrollHeight;

    const running = entries.some(entry => entry.state === "running");
    const idleState = entries.at(-1)?.state === "failed" ? "操作失败" : "就绪";
    setStatus(view.error || (running || pending.has(view.path) ? "执行中" : idleState));
  }

  async function refresh(context) {
    const revision = ++context.revision;
    clearTimeout(context.timer);
    try {
      const entries = await invoke("local_console_snapshot", {projectPath:context.path});
      if (view !== context || revision !== context.revision) return;
      render(entries);
      if (context.initial) {
        context.initial = false;
        if (!entries.some(entry => entry.source === "powershell")) run("location");
      }
    } catch (error) {
      if (view === context && revision === context.revision) setStatus(`读取失败 · ${error}`);
    } finally {
      if (view === context && revision === context.revision) {
        context.timer = setTimeout(() => refresh(context), 1000);
      }
    }
  }

  async function run(action) {
    if (!view || pending.has(view.path)) return;
    const path = view.path;
    view.error = "";
    pending.add(path);
    controls();
    setStatus("执行中");
    try {
      await invoke("local_console_run", {projectPath:path, action});
    } catch (error) {
      if (view?.path === path) view.error = `执行失败 · ${error}`;
    } finally {
      pending.delete(path);
      controls();
      if (view?.path === path) refresh(view);
    }
  }

  function leave() {
    clearTimeout(view?.timer);
    cancelAnimationFrame(view?.refreshFrame);
    view = null;
  }
  document.addEventListener("kagent:console-updated", () => {
    const context = view;
    if (!context || context.refreshFrame) return;
    context.refreshFrame = requestAnimationFrame(() => {
      context.refreshFrame = 0;
      refresh(context);
    });
  });
  pwd.addEventListener("click", () => run("location"));
  list.addEventListener("click", () => run("list"));
  document.addEventListener("kagent:workspace-left", leave);
  window.addEventListener("pagehide", event => { if (!event.persisted) leave(); });
  document.addEventListener("kagent:project-opened", event => {
    leave();
    view = {path:event.detail?.path ?? null, revision:0, initial:true, operations:new Map()};
    directory.textContent = view.path ?? "程序启动目录";
    directory.title = directory.textContent;
    output.replaceChildren(empty);
    empty.hidden = false;
    setStatus("读取中");
    controls();
    refresh(view);
  });
})();
