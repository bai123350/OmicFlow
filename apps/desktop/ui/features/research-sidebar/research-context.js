"use strict";

(() => {
  const pane = document.getElementById("research-pane");
  const locale = window.KagentLocale;
  const tr = (zh, en) => locale.text(zh, en);
  const section = document.createElement("details");
  section.className = "research-section";
  section.id = "research-context";
  section.innerHTML = `
    <summary class="research-section-title" data-en="Context">上下文</summary>
    <div class="research-section-content">
      <dl class="research-context-facts">
        <dt data-en="Model">模型</dt><dd id="research-context-model" translate="no"></dd>
        <dt data-en="Assistant">助手</dt><dd id="research-context-assistant" translate="no"></dd>
      </dl>
      <h4 class="research-context-label" data-en="Draft file path references">草稿文件路径引用</h4>
      <ul id="research-context-files" class="research-context-files"></ul>
      <h4 class="research-context-label" data-en="Project instructions">项目指令</h4>
      <dl id="research-context-versions" class="research-context-facts" hidden>
        <dt data-en="Session version">会话版本</dt><dd id="research-context-session-revision" translate="no"></dd>
        <dt data-en="Current project version">项目当前版本</dt><dd id="research-context-project-revision" translate="no"></dd>
        <dt data-en="Current version source">当前版本来源</dt><dd id="research-context-origin" translate="no"></dd>
      </dl>
      <p id="research-context-status" class="research-muted" role="status" translate="no"></p>
      <div class="research-actions">
        <button id="research-context-retry" class="research-action" type="button" data-en="Retry" hidden>重试</button>
        <button id="research-context-settings" class="research-action" type="button" data-en="Open project instruction settings" hidden>打开项目指令设置</button>
      </div>
    </div>`;
  pane.prepend(section);

  const get = name => document.getElementById(`research-context-${name}`);
  const retry = get("retry");
  const settings = get("settings");
  const status = get("status");
  const assistantKinds = {workflow:["工作流", "Workflow"], specialist:["专业助手", "Specialist"], acp:["ACP 助手", "ACP assistant"]};
  const origins = {settings:["设置中编辑", "Edited in Settings"], agents:["AGENTS.md 的已确认副本", "Reviewed copy of AGENTS.md"],
    wisp:[".wisp/WISP.md 的已确认副本", "Reviewed copy of .wisp/WISP.md"]};
  let scope = {projectPath:null, sessionId:null};
  let snapshot = null;
  let phase = "idle";
  let request = 0;
  let visible = false;
  let renderedFiles;

  function renderDraft(draft) {
    const {model, assistant, files = []} = draft;
    const modelName = model?.provider === "local" ? tr("本地模式", "Local mode") : model?.label || model?.model || model?.provider;
    get("model").textContent = modelName || (assistant?.kind === "acp" ? tr("由 ACP 助手配置", "Configured by the ACP assistant") : tr("正在读取模型…", "Loading model…"));
    const kind = assistant && assistantKinds[assistant.kind];
    get("assistant").textContent = assistant ? [assistant.title, kind && tr(...kind)].filter(Boolean).join(" · ") : tr("未选择", "None selected");

    const key = JSON.stringify([locale.language, files]);
    if (key === renderedFiles) return;
    renderedFiles = key;
    const rows = files.map(({host, path}) => {
      const row = document.createElement("li");
      const location = document.createElement("span");
      location.className = "research-meta";
      location.translate = false;
      location.textContent = host || tr("本机", "This computer");
      const reference = document.createElement("code");
      reference.translate = false;
      reference.textContent = path;
      row.append(location, reference);
      return row;
    });
    if (!rows.length) {
      const empty = document.createElement("li");
      empty.className = "research-muted";
      empty.translate = false;
      empty.textContent = tr("当前草稿暂无文件路径引用。", "The draft has no file path references.");
      rows.push(empty);
    }
    get("files").replaceChildren(...rows);
  }

  function renderInstructions() {
    function version(value) {
      if (value == null) return tr("尚未固定", "Not pinned yet");
      if (value === 0) return tr("版本 0 · 无已保存指令", "Version 0 · No saved instructions");
      return tr(`版本 ${value}`, `Version ${value}`);
    }
    get("versions").hidden = !snapshot;
    get("session-revision").textContent = snapshot ? version(snapshot.pinned) : "";
    get("project-revision").textContent = snapshot ? version(snapshot.revision) : "";
    const origin = snapshot?.revision > 0 && origins[snapshot.source];
    get("origin").textContent = origin ? tr(...origin) : "—";
    retry.hidden = phase !== "error";
    settings.hidden = !scope.projectPath;
    status.classList.toggle("research-error", phase === "error");
    let text = "";
    if (!scope.projectPath) text = tr("当前会话没有关联项目。", "This chat has no associated project.");
    else if (phase === "error") text = tr("无法读取项目指令版本。", "Could not load project instruction versions.");
    else if (phase === "loading" || !Number.isSafeInteger(scope.sessionId)) text = tr("正在读取项目指令版本…", "Loading project instruction versions…");
    else if (snapshot?.pinned == null) text = tr("首次为会话载入指令时采用项目当前版本。", "The current project version is used when instructions first load for this chat.");
    status.textContent = text;
    status.hidden = !text;
  }

  function reset() {
    request++;
    snapshot = null;
    phase = "idle";
  }

  async function load() {
    const ticket = ++request;
    phase = "loading";
    renderInstructions();
    try {
      const {revision, session_revision, session_id, source} = await window.KagentNavigation.invoke("get_project_context", scope);
      if (ticket !== request) return;
      if (session_id !== scope.sessionId || !Number.isSafeInteger(revision) || revision < 0 ||
          (session_revision != null && (!Number.isSafeInteger(session_revision) || session_revision < 0))) {
        phase = "error";
      } else {
        snapshot = {revision, pinned:session_revision, source:typeof source === "string" && Object.hasOwn(origins, source) ? source : null};
        phase = "ready";
      }
    } catch {
      if (ticket !== request) return;
      phase = "error";
    }
    renderInstructions();
  }

  function sync(invalidate = false) {
    const draft = window.KagentChat?.draftContext?.() || {};
    const {projectPath = null, sessionId = null} = draft;
    if (projectPath !== scope.projectPath || sessionId !== scope.sessionId) {
      scope = {projectPath, sessionId};
      reset();
    } else if (invalidate) reset();
    const open = section.open && !pane.hidden;
    if (!open && visible) reset();
    visible = open;
    renderDraft(draft);
    renderInstructions();
    if (open && projectPath && Number.isSafeInteger(sessionId) && phase === "idle") void load();
  }

  section.addEventListener("toggle", () => sync());
  retry.addEventListener("click", () => {
    section.firstElementChild.focus({preventScroll:true});
    sync(true);
  });
  settings.addEventListener("click", () => window.KagentSettings.open("project-context"));
  document.addEventListener("kagent:tools-updated", () => sync());
  document.addEventListener("kagent:chat-context-updated", () => sync());
  document.addEventListener("kagent:project-context-updated", ({detail}) => {
    if (detail?.projectPath === undefined || detail.projectPath === scope.projectPath) sync(true);
  });
  window.addEventListener("kagent:localechange", () => sync());
  sync();
})();
