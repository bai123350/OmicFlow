"use strict";
(() => {
  const get = id => document.getElementById("specialists-" + id);
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  const list = get("list");
  const form = get("form");
  let profiles = [];
  let original = null;
  let confirming = null;
  let busy = false;

  function status(text, failed = false) {
    get("status").textContent = text;
    get("status").dataset.error = String(failed);
  }
  function lock(value) {
    busy = value;
    for (const control of get("title").closest("section").querySelectorAll("button,input,textarea")) {
      control.disabled = value;
    }
  }
  function edit(profile) {
    original = profile;
    confirming = null;
    render();
    status("");
    get("editor-title").textContent = profile ? profile.name : "新建专家";
    get("editor-title").translate = !profile || profile.builtin;
    get("name").value = profile?.name || "";
    get("instructions").value = profile?.instructions || "";
    get("name").readOnly = get("instructions").readOnly = Boolean(profile?.builtin);
    get("save").hidden = Boolean(profile?.builtin);
    form.hidden = false;
    get("name").focus();
  }
  function closeEditor() {
    form.hidden = true;
    original = null;
  }
  function action(label, handler) {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = label;
    button.addEventListener("click", handler);
    return button;
  }
  function render() {
    list.replaceChildren(...profiles.map(profile => {
      const card = document.createElement("article");
      card.className = "specialist-card";
      const header = document.createElement("header");
      const name = document.createElement("strong");
      name.textContent = profile.name;
      name.translate = profile.builtin;
      const kind = document.createElement("small");
      kind.textContent = profile.builtin ? "内置" : "自定义";
      header.append(name, kind);
      const excerpt = document.createElement("p");
      const chars = [...profile.instructions];
      excerpt.textContent = chars.length > 110 ? chars.slice(0,110).join("") + "…" : profile.instructions;
      excerpt.translate = false;
      const buttons = document.createElement("div");
      buttons.className = "specialists-actions";
      buttons.append(action("使用专家", () => {
        if (document.body.dataset.view === "home") window.KagentNavigation.openWorkspace();
        try {
          window.KagentChat.attachAssistant({kind:"specialist", id:profile.id, title:profile.name}, "");
          document.getElementById("workspace-settings").close();
          document.getElementById("chat-question").focus();
        } catch (error) {
          status(String(error), true);
        }
      }), action(profile.builtin ? "查看指令" : "编辑", () => edit(profile)));
      if (!profile.builtin) {
        buttons.append(action(confirming === profile.id ? "确认删除" : "删除", async () => {
          if (confirming !== profile.id) {
            confirming = profile.id;
            render();
            buttonsFor(profile.id)?.querySelector("button:nth-last-child(2)")?.focus();
            return;
          }
          await mutate(() => invoke("delete_specialist", {previous:profile}));
        }));
        if (confirming === profile.id) buttons.append(action("取消删除", () => { confirming = null; render(); }));
      }
      card.dataset.specialist = profile.id;
      card.append(header, excerpt, buttons);
      return card;
    }));
  }
  function buttonsFor(id) {
    return list.querySelector('[data-specialist="' + CSS.escape(id) + '"] .specialists-actions');
  }
  async function load() {
    if (busy) return;
    lock(true);
    try {
      profiles = await invoke("list_specialists");
      confirming = null;
      closeEditor();
      render();
      get("retry").hidden = true;
      status("");
    } catch (error) {
      get("retry").hidden = false;
      status("读取专家失败 · " + error, true);
    } finally { lock(false); }
  }
  async function mutate(operation) {
    if (busy) return;
    lock(true);
    try {
      const saved = await operation();
      const id = saved?.id || confirming;
      const index = profiles.findIndex(profile => profile.id === id);
      if (saved && index < 0) profiles.push(saved);
      else if (saved) profiles[index] = saved;
      else if (index >= 0) profiles.splice(index, 1);
      confirming = null;
      closeEditor();
      render();
      status(saved ? "专家已保存。" : "专家已删除。");
      document.dispatchEvent(new Event("kagent:specialists-changed"));
    } catch (error) {
      get("retry").hidden = false;
      status(String(error), true);
    } finally { lock(false); }
  }
  get("new").addEventListener("click", () => edit(null));
  get("retry").addEventListener("click", load);
  get("cancel").addEventListener("click", closeEditor);
  form.addEventListener("submit", event => {
    event.preventDefault();
    if (original?.builtin || !form.reportValidity()) return;
    mutate(() => invoke("save_specialist", {previous:original, name:get("name").value, instructions:get("instructions").value}));
  });
  document.addEventListener("kagent:settings-tab", event => { if (event.detail === "specialists") load(); });
})();
