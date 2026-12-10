"use strict";

(() => {
  const page = document.getElementById("project-context-settings");
  page.insertAdjacentHTML("beforeend", `
    <p class="section-intro">项目指令随桌面会话交给所选模型，用于约定术语、方法和答复格式。模型仍遵循本轮问题和工具权限。</p>
    <p id="context-project" class="setting-note"></p>
    <div class="settings-stack">
    <form id="context-form" class="settings-card">
      <label for="context-draft"><strong>项目指令</strong></label>
      <textarea id="context-draft" rows="6" placeholder="例如：结果用中文说明，保留原始单位。"></textarea>
      <p class="setting-note" id="context-origin"></p>
      <div class="settings-actions"><button type="submit" class="settings-primary" id="context-save">保存指令</button>
        <button type="button" id="context-clear">清空草稿</button></div>
    </form>
    <details class="settings-card" id="context-import"><summary>从项目文件导入</summary>
      <p class="setting-note">选定一个文件并核对原文，再将它放入草稿。保存后只使用本次核对的文字，文件后续改动需重新导入。</p>
      <div class="settings-actions"><label for="context-file">文件</label><select id="context-file">
        <option value="agents">AGENTS.md</option><option value="wisp">.wisp/WISP.md</option></select>
      <button type="button" id="context-preview">预览文件</button></div>
      <div id="context-preview-panel" hidden><label for="context-content">文件原文</label>
        <textarea id="context-content" readonly rows="5"></textarea>
        <button type="button" id="context-adopt">采用为草稿</button></div>
    </details>
    <div class="settings-card"><h3>当前会话</h3><p id="context-session" class="setting-note"></p>
      <div class="settings-actions"><button type="button" id="context-reload">为当前会话重新载入</button>
      <button type="button" id="context-refresh">重新读取设置</button></div></div>
    </div>
    <p id="context-feedback" class="research-settings-feedback" role="status"></p>`);
  const get = name => document.getElementById("context-" + name);
  const ipc = (name, args) => window.__TAURI__.core.invoke(name, args);
  const labels = {settings:"设置中编辑", agents:"AGENTS.md 的已确认副本", wisp:".wisp/WISP.md 的已确认副本"};
  let project = null;
  let state = null;
  let active = false;
  let busy = false;
  let generation = 0;
  let source = "settings";
  function message(text, error = false) {
    get("feedback").textContent = text;
    get("feedback").dataset.error = String(error);
  }
  function controls() {
    const disabled = busy || !state;
    const modified = Boolean(state && (get("draft").value.trim() !== state.text || source !== state.source || state.masked));
    for (const id of ["file","preview","clear","draft","adopt"]) get(id).disabled = disabled;
    get("save").disabled = disabled || !modified;
    get("refresh").disabled = busy || !project;
    get("reload").disabled = disabled || modified || state.session_revision == null || state.session_revision === state.revision;
  }
  function resetPreview() {
    get("preview-panel").hidden = true;
    get("content").value = "";
  }
  function display(data) {
    state = data;
    source = state.source;
    get("draft").value = state.text;
    get("origin").textContent = state.masked
      ? "原文字段含已登记的凭据，已隐藏。请覆盖或清空后保存。"
      : `已保存版本 ${state.revision} · ${labels[state.source]} · 最多 4 KiB`;
    get("session").textContent = state.session_revision == null
      ? `会话 ${state.session_id} 将在本项目的首轮采用当时保存的指令。`
      : `会话 ${state.session_id} 正在使用版本 ${state.session_revision}。项目当前为版本 ${state.revision}。`;
    resetPreview();
  }
  function saved(data, feedback) {
    display(data);
    message(feedback);
    document.dispatchEvent(new CustomEvent("kagent:project-context-updated", {
      detail:{projectPath:project.path, sessionId:data.session_id},
    }));
  }
  async function request(command, args, onSuccess) {
    if (!project || busy) return;
    const ticket = generation;
    busy = true;
    controls();
    message("正在处理…");
    try {
      const data = await ipc(command, {projectPath:project.path, sessionId:window.KagentChat?.sessionId, ...args});
      if (ticket === generation) onSuccess(data);
    } catch (error) {
      if (ticket === generation) message(String(error), true);
    } finally {
      if (ticket === generation) {
        busy = false;
        controls();
      }
    }
  }
  function load() {
    generation++;
    busy = false;
    state = null;
    source = "settings";
    get("draft").value = "";
    get("origin").textContent = "";
    get("session").textContent = "";
    get("project").textContent = project ? "当前项目 · " + project.path : "先打开要配置的项目。";
    resetPreview();
    message("");
    controls();
    if (active && project) request("get_project_context", {}, data => { display(data); message(""); });
  }
  get("refresh").addEventListener("click", load);
  get("draft").addEventListener("input", () => { source = "settings"; controls(); });
  get("clear").addEventListener("click", () => {
    get("draft").value = "";
    source = "settings";
    controls();
    message("保存后清除该项目的指令。");
  });
  get("form").addEventListener("submit", event => {
    event.preventDefault();
    if (!state) return;
    request("save_project_context", {revision:state.revision, source, text:get("draft").value},
      data => saved(data, "指令已保存。"));
  });
  get("file").addEventListener("change", resetPreview);
  get("preview").addEventListener("click", () => {
    resetPreview();
    request("preview_project_context_file", {source:get("file").value}, text => {
      get("content").value = text;
      get("preview-panel").hidden = false;
      message("请核对文件内容，再决定是否采用。");
    });
  });
  get("adopt").addEventListener("click", () => {
    get("draft").value = get("content").value;
    source = get("file").value;
    resetPreview();
    controls();
    message("文件内容已放入草稿，保存后生效。");
  });
  get("reload").addEventListener("click", () => {
    if (!state) return;
    request("reload_project_context", {revision:state.revision, sessionId:state.session_id},
      data => saved(data, "当前会话下轮将使用此版本。"));
  });
  document.addEventListener("kagent:settings-tab", event => {
    active = event.detail === "project-context";
    if (active) project = history.state?.project || project;
    load();
  });
  document.addEventListener("kagent:project-opened", event => { project = event.detail; load(); });
  document.addEventListener("kagent:workspace-left", () => { project = null; active = false; load(); });
  document.addEventListener("kagent:sessions-listed", event => {
    if (active && state && state.session_id !== event.detail.active) load();
  });
  controls();
})();
