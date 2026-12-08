"use strict";

(() => {
  const get = id => document.getElementById(id);
  const sidebar = get("workspace-sidebar");
  const dialog = get("workspace-library");
  const body = get("library-body");
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  const titles = {sessions:"会话 · Sessions", mcp:"MCP 服务", skills:"Skills"};
  let project;
  let section;
  let sessions = [];
  let sessionsError = "";
  let inventory;
  let sessionVersion = 0;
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
    const el = button("", () => select(session.id));
    const title = node("span", session.title);
    title.translate = session.title === "新会话";
    title.title = session.title;
    el.append(title);
    el.dataset.sessionId = session.id;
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

  document.addEventListener("kagent:extension-inventory", event => {
    inventory = event.detail;
    for (const kind of ["mcp","skills"]) {
      const group = inventory?.[kind];
      const count = get(`sidebar-${kind}-count`);
      const builtinIds = kind === "skills"
        ? inventory.builtinSkills.map(skill => skill.name)
        : [...(inventory.builtinSources || []).map(source => source.id), ...(inventory.pubmedUrl ? ["pubmed"] : [])];
      const total = new Set([...builtinIds, ...(group?.names || [])]).size;
      const projectPending = group && !group.names;
      const unloaded = !inventory.preferencesLoaded;
      const unavailable = group?.error || (unloaded && inventory.preferencesError);
      if (unavailable) count.textContent = "!";
      else if (unloaded || (projectPending && total === 0)) count.textContent = "—";
      else count.textContent = String(total);
      count.title = group?.error || inventory.preferencesError ||
        (unloaded || projectPending ? "正在读取扩展清单…" : "");
    }
    if (dialog.open && (section === "mcp" || section === "skills")) render();
  });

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
      jump.translate = false;
      body.append(jump);
    });
  }

  function useCommand(command) {
    const input = get("chat-question");
    const commands = ["PubMed检索", "PubMed摘要", ...(inventory?.skillCommands || [])];
    const prefix = input.value.match(/^([^：:\n]+)[：:]/u);
    const material = prefix && commands.includes(prefix[1]) ? input.value.slice(prefix[0].length) : input.value;
    const needsDivider = ["论文对读", "论文筛选"].includes(command) &&
      !material.split(/\r?\n/).some(line => line.trim() === "---");
    input.value = command + "：" + material + (needsDivider ? "\n\n---\n" : "");
    const cursor = command.length + 1 + material.length;
    dialog.close();
    input.dispatchEvent(new Event("input", {bubbles:true}));
    input.focus();
    input.setSelectionRange(cursor, cursor);
  }

  function commandButton(command, label, description) {
    const item = button(label, () => useCommand(command));
    item.dataset.command = command;
    if (description) item.append(node("small",description,"library-summary"));
    return item;
  }

  function showExtensions(kind) {
    const isMcp = kind === "mcp";
    if (inventory?.preferencesError) {
      const retry = button("重新读取启用状态", () => window.KagentExtensions.readPreferences(), "library-action");
      retry.id = "library-retry-extensions";
      body.append(node("p", inventory.preferencesError, "library-summary"), retry);
    } else if (!inventory?.preferencesLoaded) {
      body.append(node("p", "正在读取内置扩展…", "library-summary"));
    }
    if (isMcp) {
      if (inventory?.pubmedUrl) {
        body.append(node("h3", "内置 PubMed MCP"),
          commandButton("PubMed检索", "检索 PubMed", "输入关键词，查看题名与 PMID。"),
          commandButton("PubMed摘要", "读取论文摘要", "输入 PMID，查看该条目的摘要。"));
      }
      if (inventory?.builtinSources?.length) {
        body.append(node("h3", "内置科研 MCP"));
        for (const source of inventory.builtinSources) {
          const entry = node("div", source.title, "library-item");
          entry.append(node("small", source.description, "library-summary"));
          body.append(entry);
        }
      }
    } else if (inventory?.builtinSkills?.length) {
      body.append(node("h3", "内置科研技能"));
      for (const skill of inventory.builtinSkills) {
        if (skill.command) {
          body.append(commandButton(skill.command, skill.title, skill.description));
        } else {
          const description = node("div", skill.title, "library-item");
          description.append(node("small", skill.description, "library-summary"));
          body.append(description);
        }
      }
    }
    body.append(node("p", isMcp ? "项目配置 · .mcp.json" : "项目技能目录 · .agents/skills/", "library-summary"));
    if (!project) {
      body.append(node("p","从项目首页打开文件夹后，可查看该项目的配置。","library-summary"));
      return;
    }
    const group = inventory?.[kind];
    const issue = group?.error;
    for (const name of group?.names || []) {
      const item = node("div",name,"library-item");
      body.append(isMcp
        ? window.KagentExtensions.projectMcpRow(item, name, group)
        : window.KagentExtensions.projectSkillRow(item, name, group.details?.get(name)));
    }
    if (issue) body.append(node("p",issue,"library-summary"));
    else if (!group?.names) body.append(node("p","正在读取项目目录…"));
    else if (!group.names.length) body.append(node("p", isMcp ? "当前项目没有配置 MCP 服务。" : "当前项目没有发现技能包。"));
    body.append(button("刷新清单", window.KagentExtensions.refresh, "library-action"));
  }

  function render() {
    body.replaceChildren();
    if (section === "sessions") showSessions();
    else showExtensions(section);
  }

  function open(kind) {
    section = kind;
    get("library-heading").textContent = titles[kind];
    for (const el of sidebar.querySelectorAll('[aria-controls="workspace-library"]')) {
      el.setAttribute("aria-expanded", String(el.dataset.library === kind));
    }
    render();
    if (!dialog.open) dialog.showModal();
    if (kind === "sessions") readSessions();
    else if (project && get("extensions-auto").checked) window.KagentExtensions.refresh();
  }

  for (const el of sidebar.querySelectorAll('[aria-controls="workspace-library"]')) {
    el.addEventListener("click", () => { selectionError = ""; open(el.dataset.library); });
  }
  get("library-close").addEventListener("click", () => dialog.close());
  dialog.addEventListener("close", () => {
    for (const el of sidebar.querySelectorAll('[aria-controls="workspace-library"]')) el.setAttribute("aria-expanded", "false");
  });
  document.addEventListener("kagent:project-opened", event => {
    project = event.detail;
    selectionError = "";
    if (dialog.open) dialog.close();
    readSessions();
  });
  document.addEventListener("kagent:history-updated", () => {
    if (document.body.dataset.view === "workspace") readSessions();
  });
  document.addEventListener("kagent:workspace-left", () => {
    sessionVersion++;
    if (dialog.open) dialog.close();
  });
})();
