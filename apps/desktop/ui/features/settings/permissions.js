"use strict";

(() => {
  const page = document.getElementById("permissions-settings");
  const capabilities = [
    ["model","对话模型请求","桌面对话、工作流和专家向所选 HTTP 模型发送材料。已开启的浏览器配对也遵循共享项目的设置。"],
    ["acp","外部 ACP Agent","桌面对话向已配置的本机 Agent 发送选中的任务。"],
    ["powershell","项目终端 PowerShell 操作","允许在项目终端查看当前目录或列出目录内容。"],
    ["hooks","本机命令钩子","运行已启用的应用命令和已信任的项目命令。提交检查被阻止时，本轮提交随之停止。"],
  ];
  page.insertAdjacentHTML("beforeend", `
    <p class="section-intro">选择应用或项目可用的能力。保存后，每次新的模型请求、Agent 调用和终端操作都会检查这些设置。</p>
    <div class="settings-actions"><label for="perm-scope">配置范围</label><select id="perm-scope"><option value="app">应用默认</option><option value="project">当前项目</option></select></div>
    <p id="perm-path" class="setting-note"></p><form class="settings-card" id="perm-form">
    ${capabilities.map(([id,title,detail]) => `<div class="setting-row">
      <label for="perm-${id}"><strong>${title}</strong><small>${detail}</small></label>
      <div><select id="perm-${id}"><option value="inherit">沿用默认</option><option value="allow">允许</option><option value="deny">阻止</option></select>
      <small id="perm-effective-${id}"></small></div></div>`).join("")}
    <div class="settings-actions"><button type="submit" id="perm-save" class="settings-primary">保存权限</button>
      <button type="button" id="perm-deny">全部阻止</button><button type="button" id="perm-inherit">全部沿用默认</button>
      <button type="button" id="perm-refresh">重新读取</button></div>
    </form><p id="perm-feedback" role="status"></p>`);
  const get = key => document.getElementById("perm-" + key);
  let project = null;
  let view = null;
  let busy = false;
  let active = false;
  let generation = 0;
  const path = () => get("scope").value === "project" ? project?.path : null;
  function rules() {
    const result = {};
    for (const [id] of capabilities) {
      const selected = get(id).value;
      result[id] = selected === "inherit" ? null : selected === "allow";
    }
    return result;
  }
  function controls() {
    get("scope").options[1].disabled = !project;
    const draft = rules();
    const unavailable = busy || !view;
    let modified = false;
    for (const [id] of capabilities) {
      get(id).disabled = unavailable;
      get(id).options[0].textContent = path() ? "沿用应用默认" : "沿用初始设置";
      if (!view) {
        get("effective-" + id).textContent = "";
        continue;
      }
      const effective = draft[id] ?? view.defaults[id];
      get("effective-" + id).textContent = `${draft[id] !== view.rules[id] ? "保存后" : "当前"} ${effective ? "允许" : "阻止"}`;
      modified ||= draft[id] !== view.rules[id];
    }
    get("save").disabled = unavailable || !modified;
    get("inherit").disabled = get("deny").disabled = unavailable;
    get("refresh").disabled = busy;
    get("path").textContent = path() ? "当前项目 · " + path() : "项目可以逐项覆盖应用默认权限。";
  }
  function display(data) {
    view = data;
    for (const [id] of capabilities) {
      get(id).value = data.rules[id] == null ? "inherit" : data.rules[id] ? "allow" : "deny";
    }
  }
  async function request(save) {
    const ticket = ++generation;
    const args = {projectPath:path()};
    if (save) Object.assign(args, {rules:rules(), revision:view.revision});
    else view = null;
    busy = true;
    controls();
    get("feedback").textContent = "正在处理…";
    try {
      const data = await window.__TAURI__.core.invoke(save ? "save_project_permissions" : "get_project_permissions", args);
      if (ticket !== generation) return;
      display(data);
      get("feedback").textContent = save ? "权限已保存。" : "";
    } catch (err) {
      if (ticket === generation) get("feedback").textContent = String(err);
    } finally {
      if (ticket === generation) {
        busy = false;
        controls();
      }
    }
  }
  function load() {
    generation++;
    view = null;
    busy = false;
    if (!project) get("scope").value = "app";
    if (active) request(false);
    else controls();
  }
  for (const [id] of capabilities) get(id).addEventListener("change", controls);
  for (const [button,value] of [["deny","deny"],["inherit","inherit"]]) {
    get(button).addEventListener("click", () => {
      for (const [id] of capabilities) get(id).value = value;
      controls();
    });
  }
  get("scope").addEventListener("change", load);
  get("refresh").addEventListener("click", load);
  get("form").addEventListener("submit", event => { event.preventDefault(); if (view && !busy) request(true); });
  document.addEventListener("kagent:settings-tab", event => {
    active = event.detail === "permissions";
    if (active) project = history.state?.project || project;
    load();
  });
  document.addEventListener("kagent:project-opened", event => { project = event.detail; load(); });
  document.addEventListener("kagent:workspace-left", () => { project = null; active = false; load(); });
  controls();
})();
