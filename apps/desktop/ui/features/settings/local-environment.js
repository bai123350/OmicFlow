"use strict";

(() => {
  const invoke = (command, args) => window.__TAURI__.core.invoke(command, args);
  const list = document.getElementById("local-tools-list");
  const refresh = document.getElementById("local-tools-refresh");
  const status = document.getElementById("local-tools-status");
  const names = {python:"Python", rscript:"Rscript", uv:"uv", node:"Node.js", npm:"npm", npx:"npx", pixi:"pixi", sci:"sci"};

  function element(tag, text) {
    const item = document.createElement(tag);
    if (text) item.textContent = text;
    return item;
  }

  function control(text, action) {
    const button = element("button", text);
    button.type = "button";
    button.addEventListener("click", action);
    return button;
  }

  function row(entry) {
    const name = names[entry.tool];
    const root = element("article");
    root.className = "local-tool";
    root.dataset.tool = entry.tool;
    const label = element("h4", name);
    const origin = entry.saved ? (entry.available ? "手动设置" : "已保存路径不可用") :
      (entry.detected ? "自动检测" : "未检测到");
    const path = element("p", entry.saved || entry.detected || "");
    path.className = "settings-path";
    const details = element("div");
    details.append(label, element("small", origin), path);
    const actions = element("div");
    actions.className = "local-tool-actions";
    const form = element("form");
    form.hidden = true;
    const inputId = `local-tool-${entry.tool}`;
    const prompt = element("label", `${name} 的完整路径`);
    prompt.htmlFor = inputId;
    const input = element("input");
    input.id = inputId;
    input.type = "text";
    input.spellcheck = false;
    input.autocomplete = "off";
    input.maxLength = 2048;
    const save = element("button", "保存路径");
    const cancel = control("取消", () => { form.hidden = true; edit.focus(); });
    const formActions = element("div");
    formActions.className = "local-tool-actions";
    formActions.append(save, cancel);
    form.append(prompt, input, formActions);
    const result = element("p");
    result.setAttribute("role", "status");
    const report = (text, error = false) => {
      result.dataset.error = String(error);
      result.textContent = text;
    };

    const edit = control("编辑路径", () => {
      input.value = entry.saved || entry.detected || "";
      form.hidden = false;
      input.focus();
    });
    const version = control("检查版本", async () => {
      version.disabled = true;
      report("正在读取版本…");
      try {
        const output = await invoke("check_local_tool_version", {tool:entry.tool});
        report(`${name} ${output}`);
      } catch (error) {
        report(String(error), true);
      } finally {
        version.disabled = false;
      }
    });
    version.disabled = !entry.available;
    const update = async nextPath => {
      save.disabled = edit.disabled = reset.disabled = true;
      try {
        const updated = await invoke("save_local_tool_path", {tool:entry.tool, path:nextPath, previous:entry.saved});
        const replacement = row(updated);
        root.replaceWith(replacement);
        replacement.querySelector("button").focus();
        status.textContent = nextPath ? `${name} 路径已保存。` : `${name} 已恢复自动检测。`;
      } catch (error) {
        report(String(error), true);
      } finally {
        save.disabled = edit.disabled = reset.disabled = false;
      }
    };
    const reset = control("恢复自动", () => update(null));
    reset.hidden = !entry.saved;
    actions.append(edit, version, reset);
    form.addEventListener("submit", event => {
      event.preventDefault();
      if (!save.disabled) update(input.value.trim() || null);
    });
    root.append(details, actions, form, result);
    return root;
  }

  async function load() {
    if (refresh.disabled) return;
    refresh.disabled = true;
    status.textContent = "正在检测本地工具…";
    try {
      const entries = await invoke("list_local_tools");
      list.replaceChildren(...entries.map(row));
      status.textContent = "";
    } catch (error) {
      status.textContent = String(error);
    } finally {
      refresh.disabled = false;
    }
  }

  refresh.addEventListener("click", load);
  document.addEventListener("kagent:settings-tab", event => { if (event.detail === "general") load(); });
})();
