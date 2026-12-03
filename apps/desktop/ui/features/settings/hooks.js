"use strict";
(() => {
  const page = document.getElementById("hooks-settings");
  page.insertAdjacentHTML("beforeend", `
    <p class="section-intro">提交前检查可以阻止本轮对话。结束钩子在桌面对话返回后记录结果。</p>
    <form class="settings-card" id="hook-summary-form"><h3>结束时汇总工具失败</h3>
      <label><input id="hook-summary" type="checkbox"> 生成失败摘要</label>
      <label for="hook-min">最少失败次数</label><input id="hook-min" type="number" min="1" max="64" required>
      <label for="hook-rate">最低失败百分比</label><input id="hook-rate" type="number" min="1" max="100" required>
      <p class="setting-note">达到两个阈值时，运行记录会显示科研、技能和 PowerShell 步骤的失败比例。只统计已记录的明确成功或失败结果。</p>
      <button id="hook-save-summary" class="settings-primary">保存摘要设置</button></form>
    <div class="settings-card"><h3>应用命令钩子</h3><p class="setting-note">本机程序以当前用户运行。标准输入只提供事件名、会话号、状态和工具计数。程序在临时目录中运行，可通过绝对路径访问当前用户有权读取的文件。</p>
      <div id="hook-list"></div><button type="button" id="hook-new">新建钩子</button>
      <form id="hook-editor" hidden><label for="hook-name">名称</label><input id="hook-name" required>
        <label for="hook-event">事件</label><select id="hook-event"><option value="UserPromptSubmit">提交前 · UserPromptSubmit</option><option value="Stop">结束后 · Stop</option></select>
        <label for="hook-exe">本机可执行文件的绝对路径</label><input id="hook-exe" required spellcheck="false" placeholder="C:\\Tools\\check.exe">
        <label for="hook-args">固定参数，每行一项</label><textarea id="hook-args" rows="3" spellcheck="false"></textarea>
        <label for="hook-time">超时（秒）</label><input id="hook-time" type="number" min="1" max="10" value="5" required>
        <label><input id="hook-enabled" type="checkbox"> 启用本钩子</label>
        <p class="setting-note">同一事件限时 20 秒。退出码 0 为通过，2 为请求阻止。提交钩子执行异常时也会阻止提交。结束钩子保留原有回执。</p>
        <button id="hook-save-command" class="settings-primary">保存钩子</button><button type="button" id="hook-cancel">取消</button>
      </form></div>
    <div class="settings-card"><h3>当前项目的钩子</h3><p><code>.kagent/hooks.json</code></p>
      <p id="hook-trust-status" class="setting-note"></p><button type="button" id="hook-preview">查看文件和命令</button>
      <button type="button" id="hook-revoke">撤销信任</button>
      <div id="hook-preview-box" hidden><pre id="hook-preview-text"></pre><button type="button" id="hook-trust">信任此版本并启用</button></div>
      <details><summary>文件格式和信任范围</summary><p class="setting-note">最多 4 项。应用命令先运行，已信任的项目命令随后运行。只执行与确认时 SHA-256 相同的配置；请同时确认配置引用的本机程序及其参数。</p>
        <pre>{"hooks":[{"name":"检查输入","event":"UserPromptSubmit","executable":"C:\\\\Tools\\\\check.exe","args":[],"timeout":5,"enabled":true}]}</pre></details>
    </div>
    <div class="settings-card"><h3>最近运行记录</h3><p id="hook-log-scope" class="setting-note"></p><div id="hook-log"></div>
      <button type="button" id="hook-refresh">重新读取</button></div><p role="status" id="hook-feedback"></p>`);
  const get = key => document.getElementById("hook-" + key);
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  let project = null, state = null, preview = null, editing = null;
  let active = false, busy = false, generation = 0;
  const projectPath = () => project?.path ?? null;
  const say = text => { get("feedback").textContent = text; };
  function action(text, click) {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = text;
    button.addEventListener("click", click);
    return button;
  }
  function edit(index) {
    editing = index;
    const h = state.config.hooks[index] || {name:"",event:"UserPromptSubmit",executable:"",args:[],timeout:5,enabled:false};
    get("name").value = h.name;
    get("event").value = h.event;
    get("exe").value = h.executable;
    get("args").value = h.args.join("\n");
    get("time").value = h.timeout;
    get("enabled").checked = h.enabled;
    get("editor").hidden = false;
    get("name").focus();
  }
  function render() {
    const disabled = busy || !state;
    for(const id of ["summary","save-summary","new","save-command","refresh"]) get(id).disabled = disabled && !(id === "refresh" && !busy);
    get("new").disabled = disabled || state.config.hooks.length >= 4;
    get("min").disabled = get("rate").disabled = disabled || !get("summary").checked;
    get("preview").disabled = disabled || !project;
    get("revoke").disabled = disabled || !state?.trusted_digest;
    get("trust").disabled = disabled || !preview || preview.digest === state?.trusted_digest;
    get("preview-box").hidden = !preview;
    get("preview-text").textContent = preview ? `SHA-256 ${preview.digest}\n${JSON.stringify(preview.hooks,null,2)}` : "";
    get("trust-status").textContent = project ? state?.trusted_digest ? "已确认的文件版本 · " + state.trusted_digest : "尚未信任此项目的钩子文件。" : "打开项目后可查看其钩子。";
    get("log-scope").textContent = project ? project.path : "无项目的桌面对话";
    const list = get("list");
    list.replaceChildren();
    for (const [i,h] of (state?.config.hooks || []).entries()) {
      const row = document.createElement("div"), label = document.createElement("span");
      label.textContent = `${h.name} · ${h.event} · ${h.enabled ? "已启用" : "已停用"} `;
      row.append(label,action("编辑",()=>edit(i)),action(h.enabled?"停用":"启用",()=>{
        const config = structuredClone(state.config); config.hooks[i].enabled = !h.enabled; save(config);
      }),action("删除",()=>{const config=structuredClone(state.config);config.hooks.splice(i,1);save(config);}));
      for(const button of row.querySelectorAll("button")) button.disabled = disabled;
      list.append(row);
    }
    if (!list.childElementCount) list.textContent = "尚未配置应用命令。";
    const log = get("log");
    log.replaceChildren();
    for(const item of state?.recent || []) {
      const row=document.createElement("div"), title=document.createElement("strong"), note=document.createElement("p");
      title.textContent = `${new Date(item.created*1000).toLocaleString()} · ${item.event} · 会话 ${item.session}`;
      note.textContent=item.note; row.append(title,note); log.append(row);
    }
    if(!log.childElementCount) log.textContent="暂无运行记录。";
  }
  function display(data) {
    state = data;
    get("summary").checked = state.config.summary;
    get("min").value = state.config.min_failures;
    get("rate").value = state.config.failure_percent;
    get("editor").hidden = true; editing = null;
  }
  async function request(command, args, done) {
    if(busy) return;
    const ticket=generation; busy=true; render(); say("正在处理…");
    try {
      const result=await invoke(command,{projectPath:projectPath(),...args});
      if(ticket===generation) done(result);
    } catch(error) { if(ticket===generation) say(String(error)); }
    finally { if(ticket===generation){busy=false;render();} }
  }
  function save(config) {
    if(!state) return;
    request("save_hook_settings",{revision:state.revision,config},data=>{display(data);say("钩子设置已保存。");});
  }
  function load() {
    generation++; state=null; preview=null; busy=false; editing=null; get("editor").hidden=true;
    render();say("");
    if(active) request("get_hook_settings",{},data=>{display(data);say("");});
  }
  get("summary").addEventListener("change",render);
  get("summary-form").addEventListener("submit", e=>{
    e.preventDefault();
    if(state) save({...state.config,summary:get("summary").checked,
      min_failures:get("min").valueAsNumber || state.config.min_failures,
      failure_percent:get("rate").valueAsNumber || state.config.failure_percent});
  });
  get("new").addEventListener("click",()=>edit(-1));
  get("cancel").addEventListener("click",()=>{editing=null;get("editor").hidden=true;});
  get("editor").addEventListener("submit",e=>{
    e.preventDefault();
    if(!state || editing===null) return;
    const config=structuredClone(state.config);
    const hook={name:get("name").value.trim(),event:get("event").value,executable:get("exe").value.trim(),args:get("args").value ? get("args").value.split("\n") : [],
      timeout:get("time").valueAsNumber,enabled:get("enabled").checked};
    if(editing<0) config.hooks.push(hook); else config.hooks[editing]=hook;
    save(config);
  });
  get("preview").addEventListener("click",()=>{preview=null;request("preview_project_hooks",{},p=>{preview=p;say("请核对每项程序、参数与事件。");});});
  get("trust").addEventListener("click",()=>{if(preview)request("trust_project_hooks",{digest:preview.digest,previous:state.trusted_digest},
    data=>{display(data);preview=null;say("已信任核对过的文件版本。");});});
  get("revoke").addEventListener("click",()=>request("trust_project_hooks",{digest:null,previous:state.trusted_digest},
    data=>{display(data);preview=null;say("已撤销项目钩子信任。");}));
  get("refresh").addEventListener("click",load);
  document.addEventListener("kagent:settings-tab",e=>{active=e.detail==="hooks";if(active) project=history.state?.project||project;load();});
  document.addEventListener("kagent:project-opened",e=>{project=e.detail;load();});
  document.addEventListener("kagent:workspace-left",()=>{project=null;active=false;load();});
  render();
})();
