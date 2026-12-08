"use strict";

(() => {
  const root = document.getElementById("user-habits");
  root.innerHTML = `
    <h3>全局科研习惯</h3>
    <p class="setting-note">保存常用单位、语言或报告格式。桌面模型从下一轮开始使用，当前问题和项目指令优先。</p>
    <label><input id="habits-enabled" type="checkbox"> 在桌面对话中使用全局习惯</label>
    <div id="habits-list"></div>
    <div class="settings-actions"><button type="button" id="habits-add">新增全局习惯</button>
      <button type="button" id="habits-refresh">重新读取</button></div>
    <form id="habits-editor" hidden>
      <label for="habits-draft" id="habits-label">新增全局习惯</label>
      <textarea id="habits-draft" rows="3" placeholder="例如：整理实验结果时使用国际单位制。"></textarea>
      <div class="settings-actions"><button type="submit" id="habits-save" class="settings-primary">保存习惯</button>
        <button type="button" id="habits-cancel">取消</button></div>
    </form>
    <p id="habits-feedback" role="status" class="research-settings-feedback"></p>`;

  const get = id => document.getElementById("habits-" + id);
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  let revision = 0;
  let state = null;
  let busy = false;
  let editing = null;

  function note(message, failed = false) {
    get("feedback").textContent = message;
    get("feedback").dataset.error = String(failed);
  }

  function controls() {
    root.querySelectorAll("button, input, textarea").forEach(el => { el.disabled = busy || !state; });
    get("refresh").disabled = busy;
    get("add").disabled = busy || !state || !get("editor").hidden || state.entries.length >= 12;
    get("save").disabled = busy || !state || !get("draft").value.trim() ||
      Boolean(editing && !state.entries.some(entry => entry.id === editing));
  }

  function editor(entry) {
    editing = entry?.id ?? null;
    get("label").textContent = entry ? "编辑全局习惯" : "新增全局习惯";
    get("draft").value = entry?.text ?? "";
    get("editor").hidden = false;
    note("");
    controls();
    get("draft").focus();
  }

  function closeEditor() {
    get("editor").hidden = true;
    get("draft").value = "";
    editing = null;
    controls();
  }

  function action(label, callback) {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = label;
    button.addEventListener("click", callback);
    return button;
  }

  function render() {
    get("enabled").checked = state.enabled;
    const list = get("list");
    list.replaceChildren();
    if (!state.entries.length) list.textContent = "尚未保存全局习惯。";
    for (const entry of state.entries) {
      const row = document.createElement("div");
      row.className = "setting-row";
      const text = document.createElement("p");
      text.textContent = entry.masked ? "内容含已保存的凭据，已隐藏。可替换或删除。" : entry.text;
      text.translate = entry.masked;
      const buttons = document.createElement("div");
      buttons.className = "settings-actions";
      const edit = action("编辑", () => editor(entry));
      const remove = action("删除", () => {
        const confirm = action("确认删除", () => change({action: "delete", id: entry.id}));
        const cancel = action("取消", () => { buttons.replaceChildren(edit, remove); remove.focus(); });
        buttons.replaceChildren(confirm, cancel);
        cancel.focus();
      });
      buttons.append(edit, remove);
      row.append(text, buttons);
      list.append(row);
    }
    controls();
  }

  async function load() {
    const current = ++revision;
    busy = true;
    controls();
    note("正在读取全局习惯…");
    try {
      const result = await invoke("get_user_habits");
      if (current !== revision) return;
      state = result;
      render();
      note("");
    } catch (error) {
      if (current === revision) note(String(error), true);
    } finally {
      if (current === revision) { busy = false; controls(); }
    }
  }

  async function change(change) {
    if (busy || !state) return;
    const current = ++revision;
    busy = true;
    controls();
    try {
      const result = await invoke("edit_user_habits", {revision: state.revision, change});
      if (current !== revision) return;
      state = result;
      if (change.action === "add" || change.action === "replace" || (change.action === "delete" && change.id === editing)) {
        closeEditor();
      }
      render();
      note("全局习惯已保存。");
    } catch (error) {
      if (current !== revision) return;
      get("enabled").checked = state.enabled;
      note(String(error), true);
    } finally {
      if (current === revision) { busy = false; controls(); }
    }
  }

  get("enabled").addEventListener("change", () => change({action: "enable", enabled: get("enabled").checked}));
  get("add").addEventListener("click", () => editor(null));
  get("cancel").addEventListener("click", closeEditor);
  get("refresh").addEventListener("click", load);
  get("draft").addEventListener("input", controls);
  get("editor").addEventListener("submit", event => {
    event.preventDefault();
    if (get("save").disabled) return;
    const text = get("draft").value.trim();
    change(editing ? {action: "replace", id: editing, text} : {action: "add", text});
  });
  document.addEventListener("kagent:settings-tab", event => {
    if (event.detail === "memory") load();
  });
  controls();
})();
