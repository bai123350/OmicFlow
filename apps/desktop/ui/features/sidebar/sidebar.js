"use strict";

(() => {
  const get = id => document.getElementById(id);
  const sidebar = get("workspace-sidebar");
  const dialog = get("workspace-library");
  const body = get("library-body");
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  const titles = {sessions:"会话 · Sessions", mcp:"MCP 服务", skills:"Skills", settings:"工作台设置"};
  let project;
  let section;
  let sessions = [];
  let sessionsError = "";
  let inventory;
  let sessionVersion = 0;
  let inventoryVersion = 0;
  let selecting = false;
  let selectionError = "";

  function node(tag, text, className) {
    const el = document.createElement(tag);
    el.textContent = text;
    if (className) el.className = className;
    return el;
  }

  function button(label, action, className = "library-item") {
    const el = node("button", label, className);
    el.type = "button";
    el.addEventListener("click", action);
    return el;
  }

  function sessionButton(session) {
    const el = button(session.title, () => select(session.id));
    el.dataset.sessionId = session.id;
    el.title = session.title;
    if (session.active) el.setAttribute("aria-current", "true");
    return el;
  }

  function renderSidebarSessions() {
    const list = get("sidebar-session-list");
    list.replaceChildren(...sessions.slice(0, 8).map(sessionButton));
    if (sessionsError) list.append(node("span", "会话读取失败", "library-summary"));
  }

  async function readSessions() {
    const version = ++sessionVersion;
    try {
      const entries = await invoke("chat_sessions");
      if (version !== sessionVersion) return;
      sessions = entries;
      sessionsError = "";
      document.dispatchEvent(new CustomEvent("kagent:sessions-listed", {
        detail:{active:entries.find(s => s.active)?.id ?? null, multiple:entries.length > 1},
      }));
    } catch (err) {
      if (version !== sessionVersion) return;
      sessionsError = String(err);
    }
    renderSidebarSessions();
    if (dialog.open && section === "sessions") render();
  }

  async function readInventory() {
    const version = ++inventoryVersion;
    try {
      const data = await invoke("project_extensions", {projectPath:project?.path ?? null});
      if (version !== inventoryVersion) return;
      inventory = data;
    } catch (err) {
      if (version !== inventoryVersion) return;
      inventory = {skills:[], mcp:[], skills_error:String(err), mcp_error:String(err)};
    }
    for (const kind of ["mcp","skills"]) {
      get(`sidebar-${kind}-count`).textContent = inventory[`${kind}_error`] ? "!" : String(inventory[kind].length);
      const preview = get(`sidebar-${kind}-preview`);
      preview.textContent = inventory[kind].slice(0, 2).join(" · ");
      preview.title = preview.textContent;
      preview.hidden = !preview.textContent;
    }
    if (dialog.open && (section === "mcp" || section === "skills")) render();
  }

  async function select(id) {
    const active = sessions.find(item => item.active);
    if (selecting || !active) return;
    if (id === active.id) {
      if (dialog.open) dialog.close();
      get("chat-question").focus();
      return;
    }
    selecting = true;
    selectionError = "";
    try {
      await window.KagentChat.selectSession(id, active.id);
      await readSessions();
      if (dialog.open) dialog.close();
      if (document.body.dataset.view === "workspace") get("chat-question").focus();
    } catch (err) {
      if (document.body.dataset.view === "workspace") {
        selectionError = String(err);
        if (!dialog.open) open("sessions");
      }
    } finally {
      selecting = false;
      if (dialog.open && section === "sessions") render();
    }
  }

  function showSessions() {
    const create = button("新建会话", () => select(null), "library-action");
    create.id = "library-new-session";
    create.disabled = !sessions.length || selecting;
    body.append(create);
    if (selectionError) body.append(node("p", selectionError, "library-summary"));
    if (sessionsError) {
      body.append(node("p", sessionsError, "library-summary"), button("重新读取会话", readSessions));
      return;
    }
    for (const session of sessions) {
      const item = sessionButton(session);
      if (session.active) item.append(" · 当前");
      body.append(item);
    }
    const turns = Array.from(get("chat-log").querySelectorAll(".chat-turn"));
    if (turns.length) body.append(node("h3", "当前会话的消息"));
    turns.map((turn, index) => ({turn, index})).reverse().forEach(({turn, index}) => {
      const question = turn.querySelector(".chat-user").textContent;
      const jump = button(question, () => {
        dialog.close();
        const target = turn.isConnected ? turn : get("chat-log").querySelectorAll(".chat-turn")[index];
        if (target) {
          target.tabIndex = -1;
          target.focus({preventScroll:true});
          target.scrollIntoView({block:"nearest"});
        }
      });
      jump.dataset.turnIndex = index;
      body.append(jump);
    });
  }

  function showExtensions(kind) {
    if (!project) {
      body.append(node("p","从项目首页打开文件夹后，可查看该项目的配置。","library-summary"));
      return;
    }
    const isMcp = kind === "mcp";
    body.append(node("p", isMcp ? "项目配置 · .mcp.json" : "项目技能目录 · .agents/skills/", "library-summary"));
    if (!inventory) { body.append(node("p","正在读取项目目录…")); return; }
    const issue = inventory[`${kind}_error`];
    for (const name of inventory[kind]) body.append(node("div",name,"library-item"));
    if (issue) body.append(node("p",issue,"library-summary"));
    else if (!inventory[kind].length) body.append(node("p", isMcp ? "当前项目没有配置 MCP 服务。" : "当前项目没有发现技能包。"));
    else body.append(node("p", isMcp ? "此处列出已配置的服务。MCP 客户端尚未接入。" : "此处列出已发现的技能包。当前版本仅展示清单。", "library-summary"));
    body.append(button("刷新清单", readInventory, "library-action"));
  }

  function showSettings() {
    const model = button(`选择模型 · ${get("chat-model-name").textContent}`, () => {
      dialog.close();
      const toggle = get("chat-model-toggle");
      toggle.focus();
      if (toggle.getAttribute("aria-expanded") !== "true") toggle.click();
    });
    model.id = "library-model";
    model.disabled = get("chat-model-toggle").disabled;
    const servers = button(`添加服务器 · 已配置 ${get("total").textContent} 台`, () => {
      dialog.close();
      get("add").click();
    });
    servers.id = "library-servers";
    body.append(model, servers);
    if (project) body.append(node("p", `项目目录　${project.path}`, "library-summary"));
  }

  function render() {
    body.replaceChildren();
    if (section === "sessions") showSessions();
    else if (section === "settings") showSettings();
    else showExtensions(section);
  }

  function open(kind) {
    section = kind;
    get("library-heading").textContent = titles[kind];
    for (const el of sidebar.querySelectorAll("[data-library]")) {
      el.setAttribute("aria-expanded", String(el.dataset.library === kind));
    }
    render();
    if (!dialog.open) dialog.showModal();
    if (kind === "sessions") readSessions();
    else if (kind !== "settings" && project) readInventory();
  }

  for (const el of sidebar.querySelectorAll("[data-library]")) {
    el.addEventListener("click", () => { selectionError = ""; open(el.dataset.library); });
  }
  get("library-close").addEventListener("click", () => dialog.close());
  dialog.addEventListener("close", () => {
    for (const el of sidebar.querySelectorAll("[data-library]")) el.setAttribute("aria-expanded", "false");
  });
  document.addEventListener("kagent:project-opened", event => {
    project = event.detail;
    inventory = null;
    selectionError = "";
    for (const kind of ["mcp","skills"]) {
      get(`sidebar-${kind}-count`).textContent = "—";
      get(`sidebar-${kind}-preview`).hidden = true;
    }
    if (dialog.open) dialog.close();
    readSessions();
    readInventory();
  });
  document.addEventListener("kagent:history-updated", () => {
    if (document.body.dataset.view === "workspace") readSessions();
  });
  document.addEventListener("kagent:workspace-left", () => {
    inventoryVersion++;
    sessionVersion++;
    if (dialog.open) dialog.close();
  });
})();
