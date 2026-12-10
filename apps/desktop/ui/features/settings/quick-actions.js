"use strict";

(() => {
  const get = id => document.getElementById(id);
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  const list = get("quick-actions-list");
  const add = get("quick-actions-add");
  const save = get("quick-actions-save");
  const reload = get("quick-actions-reload");
  const status = get("quick-actions-status");
  const menu = get("selection-actions");
  const log = get("chat-log");
  const composer = get("chat-question");
  const builtin = "research-literature";
  let actions = [];
  let draft = [];
  let workflows = [];
  let initialized = false;
  let pending = false;
  let loadId = 0;
  let selected;

  function button(label, action) {
    const b = document.createElement("button");
    b.type = "button";
    b.textContent = label;
    b.addEventListener("click", action);
    return b;
  }
  function note(text, error = false) {
    status.dataset.error = String(error);
    status.textContent = text;
  }
  function updateControls() {
    add.disabled = pending || !initialized || !workflows.length || draft.length >= 64;
    save.disabled = pending || !initialized || JSON.stringify(draft) === JSON.stringify(actions)
      || draft.some(a => !a.label.trim() || (a.id !== builtin && !workflows.some(w => w.id === a.workflow_id)));
    list.inert = pending;
    reload.disabled = pending;
  }
  function render(focusId) {
    list.replaceChildren(...draft.map((action, index) => {
      const card = document.createElement("div");
      card.className = "quick-action-card";
      card.dataset.id = action.id;
      const fields = document.createElement("div");
      const name = document.createElement("input");
      name.type = "text";
      name.value = action.label;
      name.maxLength = 80;
      name.placeholder = "动作名称";
      name.setAttribute("aria-label", "动作名称");
      name.addEventListener("input", () => { action.label = name.value; updateControls(); });
      const on = document.createElement("label");
      const toggle = document.createElement("input");
      toggle.type = "checkbox";
      toggle.checked = action.enabled;
      toggle.addEventListener("change", () => { action.enabled = toggle.checked; updateControls(); });
      on.append(toggle, " 启用");
      fields.append(name, on);
      const options = document.createElement("div");
      const binding = document.createElement("div");
      binding.className = "quick-action-binding";
      const controls = document.createElement("div");
      controls.className = "quick-action-controls";
      if (action.id === builtin) {
        const text = document.createElement("small");
        text.textContent = "内置动作 · 在当前会话准备文献调研";
        binding.append(text);
      } else {
        const select = document.createElement("select");
        select.setAttribute("aria-label", "绑定工作流");
        select.replaceChildren(...workflows.map(w => new Option(w.title, w.id)));
        select.value = action.workflow_id;
        if (select.selectedIndex < 0) select.prepend(new Option("请选择已保存的工作流", "", true, true));
        const open = button("打开工作流", async () => {
          try { await window.KagentWorkflows.open(action.workflow_id); }
          catch (error) { note("打开工作流失败 · " + error, true); }
        });
        open.disabled = !select.value;
        select.addEventListener("change", () => {
          action.workflow_id = select.value;
          open.disabled = !select.value;
          updateControls();
        });
        binding.append(select, open);
      }
      for (const [label, dir] of [["上移", -1], ["下移", 1]]) {
        const adjacent = index + dir;
        const move = button(label, () => {
          [draft[index], draft[adjacent]] = [draft[adjacent], draft[index]];
          render(action.id);
        });
        move.disabled = adjacent < 0 || adjacent >= draft.length;
        controls.append(move);
      }
      if (action.id !== builtin) controls.append(button("移除", () => {
        draft.splice(index, 1);
        render(draft[Math.min(index, draft.length - 1)].id);
      }));
      options.append(binding,controls);
      card.append(fields, options);
      return card;
    }));
    updateControls();
    if (focusId) [...list.children].find(node => node.dataset.id === focusId)?.querySelector("input").focus();
  }
  async function loadSettings(discard = false) {
    if (pending) return;
    const id = ++loadId;
    pending = true; updateControls();
    note("正在读取快捷动作…");
    try {
      const [saved, templates] = await Promise.all([invoke("quick_action_list"), window.KagentWorkflows.list()]);
      if (id !== loadId) return;
      if (discard || !initialized || JSON.stringify(draft) === JSON.stringify(actions)) {
        actions = saved;
        draft = structuredClone(saved);
      }
      workflows = templates;
      initialized = true;
      note("");
      render();
    } catch (error) {
      initialized = false;
      note("读取失败 · " + error, true);
    } finally {
      pending = false; updateControls();
    }
  }
  add.addEventListener("click", () => {
    const first = workflows[0];
    if (!first || pending) return;
    const action = {id:crypto.randomUUID(),label:first.title,enabled:true,workflow_id:first.id};
    draft.push(action);
    render(action.id);
  });
  reload.addEventListener("click", () => loadSettings(true));
  save.addEventListener("click", async () => {
    if (save.disabled) return;
    pending = true; updateControls();
    try {
      actions = await invoke("quick_action_save", {previous:actions, actions:draft});
      draft = structuredClone(actions);
      render();
      note("快捷动作已保存。");
    } catch (error) {
      note("保存失败 · " + error, true);
    } finally {
      pending = false; updateControls();
    }
  });
  document.addEventListener("kagent:settings-tab", event => {
    if (event.detail === "quick-actions") loadSettings();
  });

  function hide() {
    selected = undefined;
    menu.hidden = true;
  }
  function validSelection(selection) {
    return selection && !selection.isCollapsed && selection.rangeCount &&
      log.contains(selection.anchorNode) && log.contains(selection.focusNode);
  }
  async function apply(action) {
    const text = selected?.text;
    if (!text || selected.range.collapsed || !log.contains(selected.range.commonAncestorContainer) || composer.readOnly ||
        document.body.dataset.view !== "workspace") { hide(); return; }
    hide();
    try {
      if (action.id === builtin) {
        window.KagentWorkflows.clear();
        const extra = composer.value.trim();
        composer.value = "调研文献：" + text + (extra ? "\n" + extra : "");
        composer.dispatchEvent(new Event("input", {bubbles:true}));
        composer.focus();
      } else {
        await window.KagentWorkflows.prepare(action.workflow_id, text);
      }
    } catch (error) {
      const report = get("chat-error");
      report.textContent = String(error);
      report.hidden = false;
    }
  }
  function show(event) {
    const selection = window.getSelection();
    if (!validSelection(selection) || composer.readOnly || document.querySelector("dialog[open]")) { hide(); return; }
    const text = selection.toString().trim();
    const enabled = actions.filter(action => action.enabled);
    if (!text || !enabled.length) { hide(); return; }
    const range = selection.getRangeAt(0).cloneRange();
    selected = {text,range};
    menu.replaceChildren(...enabled.map(action => button(action.label, () => apply(action))));
    menu.hidden = false;
    const bounds = range.getBoundingClientRect();
    const x = event?.type === "contextmenu" ? event.clientX : bounds.left;
    const y = event?.type === "contextmenu" ? event.clientY : bounds.bottom;
    menu.style.left = Math.max(4, Math.min(x, innerWidth - menu.offsetWidth - 4)) + "px";
    menu.style.top = Math.max(4, Math.min(y + 4, innerHeight - menu.offsetHeight - 4)) + "px";
    if (event?.type === "contextmenu") { event.preventDefault(); menu.querySelector("button").focus(); }
  }
  log.addEventListener("pointerup", show);
  log.addEventListener("keyup", event => { if (event.shiftKey) show(); });
  log.addEventListener("keydown", event => {
    if (event.key === "F10" && event.shiftKey && validSelection(window.getSelection())) {
      show();
      if (!menu.hidden) { event.preventDefault(); menu.querySelector("button").focus(); }
    }
  });
  log.addEventListener("contextmenu", show);
  menu.addEventListener("pointerdown", event => event.preventDefault());
  document.addEventListener("pointerdown", event => { if (!menu.contains(event.target)) hide(); });
  document.addEventListener("keydown", event => { if (event.key === "Escape" && !menu.hidden) { hide(); log.focus(); } });
  document.addEventListener("kagent:project-opened", hide);
  document.addEventListener("kagent:workspace-left", hide);
  log.addEventListener("scroll", hide);
  window.addEventListener("resize", hide);
  const startup = loadId;
  invoke("quick_action_list").then(saved => { if (loadId === startup) actions = saved; }).catch(() => {});
})();
