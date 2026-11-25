"use strict";

(() => {
  const directory = document.getElementById("local-directory");
  const command = document.getElementById("local-command");
  const output = document.getElementById("local-output");
  const status = document.getElementById("local-terminal-status");
  const pwd = document.getElementById("local-pwd");
  const list = document.getElementById("local-list");
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  const pending = new Set();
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

  function render(entries) {
    const lines = entries.map(entry => {
      const prompt = entry.source === "powershell" ? "PS>" : "[科研工具]";
      const result = {running:"执行中", succeeded:"完成", failed:"失败"}[entry.state];
      return [`${prompt} ${entry.command}`, entry.output, `[${result}]`].filter(Boolean).join("\n");
    }).join("\n\n") || "等待本机操作…";
    const running = entries.some(entry => entry.state === "running");
    const last = entries.at(-1);
    const current = entries.findLast(entry => entry.state === "running") ?? last;
    const label = current ? `${current.source === "powershell" ? "PS>" : "[科研工具]"} ${current.command}` : "";
    if (command.textContent !== label) {
      command.textContent = command.title = label;
      command.hidden = !label;
    }
    const idleState = last?.state === "failed" ? "操作失败" : "就绪";
    setStatus(view.error || (running || pending.has(view.path) ? "执行中" : idleState));
    if (output.textContent !== lines) {
      const atBottom = output.scrollTop + output.clientHeight >= output.scrollHeight - 4;
      output.textContent = lines;
      if (atBottom) output.scrollTop = output.scrollHeight;
    }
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
    view = null;
  }
  pwd.addEventListener("click", () => run("location"));
  list.addEventListener("click", () => run("list"));
  document.addEventListener("kagent:workspace-left", leave);
  window.addEventListener("pagehide", event => { if (!event.persisted) leave(); });
  document.addEventListener("kagent:project-opened", event => {
    leave();
    view = {path:event.detail?.path ?? null, revision:0, initial:true};
    directory.textContent = view.path ?? "程序启动目录";
    directory.title = directory.textContent;
    output.textContent = "";
    command.textContent = command.title = "";
    command.hidden = true;
    setStatus("读取中");
    controls();
    refresh(view);
  });
})();
