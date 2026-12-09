"use strict";

(() => {
  const pane = document.getElementById("research-pane");
  const locale = window.KagentLocale;
  const tr = (zh, en) => locale.text(zh, en);
  const section = document.createElement("details");
  section.className = "research-section";
  section.id = "research-context";
  section.open = true;
  section.innerHTML = `
    <summary class="research-section-title">
      <svg class="research-section-icon" aria-hidden="true" width="18" height="18"><use href="features/research-sidebar/icons.svg#context"></use></svg>
      <span data-en="Context">上下文</span>
    </summary>
    <div class="research-section-content">
      <dl class="research-context-facts research-context-overview">
        <dt data-en="Model">模型</dt><dd id="research-context-model" translate="no"></dd>
        <dt data-en="Assistant">助手</dt><dd id="research-context-assistant" translate="no"></dd>
        <dt data-en="Draft file references">草稿文件引用</dt>
        <dd><ul id="research-context-files" class="research-context-files"></ul></dd>
      </dl>
      <details id="research-context-instructions">
        <summary class="research-context-summary">
          <span data-en="Project instructions">项目指令</span>
          <span id="research-context-status" role="status" translate="no"></span>
        </summary>
        <div class="research-context-instruction-body">
          <dl id="research-context-versions" class="research-context-facts" hidden>
            <dt data-en="Chat version">会话版本</dt><dd id="research-context-session-revision" translate="no"></dd>
            <dt data-en="Project version">项目当前版本</dt><dd id="research-context-project-revision" translate="no"></dd>
            <dt data-en="Version source">当前版本来源</dt><dd id="research-context-origin" translate="no"></dd>
          </dl>
          <p id="research-context-note" translate="no" hidden></p>
          <div class="research-actions">
            <button id="research-context-retry" class="research-action" type="button" data-en="Retry" hidden>重试</button>
            <button id="research-context-settings" class="research-action" type="button" data-en="Open instruction settings" hidden>打开指令设置</button>
          </div>
        </div>
      </details>
    </div>`;
  const experiments = pane.querySelector("#open-registered-experiments");
  if (experiments) experiments.after(section);
  else pane.prepend(section);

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
    get("assistant").classList.toggle("research-context-empty", !assistant);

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
      empty.className = "research-context-empty";
      empty.translate = false;
      empty.textContent = tr("无", "None");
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
    status.classList.toggle("research-context-error", phase === "error");
    let summary, note = "";
    if (!scope.projectPath) {
      summary = tr("未关联项目", "No project");
      note = tr("进入项目后可管理该项目的指令。", "Open a project to manage its instructions.");
    } else if (phase === "error") summary = tr("读取失败", "Could not load");
    else if (!Number.isSafeInteger(scope.sessionId)) summary = tr("等待会话", "Waiting for chat");
    else if (phase === "loading") summary = tr("读取中…", "Loading…");
    else if (!snapshot) summary = tr("尚未读取", "Not loaded");
    else {
      const {pinned, revision} = snapshot;
      if (!revision && !pinned) summary = tr("无已保存指令", "No saved instructions");
      else if (pinned == null) summary = tr(`未固定 · 项目 v${revision}`, `Not pinned · Project v${revision}`);
      else if (pinned === revision) summary = tr(`已固定 v${pinned}`, `Pinned to v${pinned}`);
      else summary = tr(`会话 v${pinned} · 项目 v${revision}`, `Chat v${pinned} · Project v${revision}`);
      if (pinned == null) note = tr("会话首次载入指令时，将采用当时的项目版本。",
        "This chat will use the project version available when its instructions first load.");
    }
    if (status.textContent !== summary) status.textContent = summary;
    get("note").textContent = note;
    get("note").hidden = !note;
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
      get("instructions").open = false;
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
    get("instructions").firstElementChild.focus({preventScroll:true});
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
