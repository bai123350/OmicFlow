"use strict";

(() => {
  const page = document.getElementById("remote-access-settings");
  page.insertAdjacentHTML("beforeend", `
    <p class="section-intro">在浏览器查看指定会话的最近 16 轮问答，可按需开放仅使用文本的模型讨论。</p>
    <div class="settings-card remote-access-card"><h3>浏览器接入</h3>
      <form id="remote-access-form"><fieldset id="remote-fields">
        <label for="remote-project">共享项目</label><select id="remote-project" required></select>
        <label for="remote-session">共享会话</label><select id="remote-session" required></select>
        <p class="setting-note">会话独立于项目。该会话在其他项目下保存的问答也会显示。</p>
        <label for="remote-port">本机回环端口</label><input id="remote-port" type="number" min="0" max="65535" value="0" required>
        <small>填写 0 自动分配端口。已有隧道时，填写其指向的本机端口。</small>
        <label for="remote-origin">隧道的 HTTPS 地址（可选）</label><input id="remote-origin" type="url" placeholder="https://research.example.org">
        <small>其他设备通过自行配置的 HTTPS 隧道访问，将该域名的根路径转发到下方回环地址。</small>
        <label><input type="checkbox" id="remote-ask"> 允许使用当前桌面模型进行文本问答</label>
        <small>每个配对码最多 24 次问答。桌面会话的文字摘要随问题交给所选模型。</small>
      </fieldset><button type="submit" class="settings-primary" id="remote-start">启动接入</button></form>
      <p id="remote-state" role="status"></p>
      <div id="remote-control" hidden><p id="remote-bound"></p>
        <label for="remote-link">配对链接</label>
        <input type="password" id="remote-link" autocomplete="off" readonly>
        <div class="remote-buttons"><button type="button" id="remote-copy">复制配对链接</button>
        <button type="button" id="remote-show">显示链接</button>
        <button type="button" id="remote-rotate">更换配对码</button>
        <button type="button" id="remote-stop">停止接入</button></div>
        <small>持有链接即可访问此会话。更换配对码或停止接入会中断现有连接，清除本次远程讨论。</small>
      </div><button type="button" id="remote-refresh">刷新状态</button>
      <p id="remote-error" role="alert" hidden></p>
    </div>`);
  const get = id => document.getElementById("remote-" + id);
  const dialog=document.getElementById("workspace-settings");
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  let busy=false, status=null;
  let active=false, scopeRevision=0;
  function setError(text=""){ get("error").textContent=text; get("error").hidden=!text; }
  function clearLink(){ get("link").value=""; get("link").type="password"; get("show").textContent="显示链接"; }
  function controls() {
    const running=Boolean(status?.running);
    get("fields").disabled=busy||running;
    get("access-form").hidden=running;
    get("start").hidden=running;
    get("start").disabled=busy||!status||!get("project").value||!get("session").value;
    get("control").hidden=!running;
    for(const id of ["refresh","stop","rotate"]) get(id).disabled=busy;
    get("copy").disabled=get("show").disabled=busy||!get("link").value;
    get("state").textContent=busy?"正在处理…":!status?"尚未读取状态":running?"正在运行":"已关闭";
    get("bound").textContent=running?`${status.project_name} · 会话 ${status.session_id} · ${status.allow_questions ? status.model + " 文本问答" : "只读"} · http://127.0.0.1:${status.port}`:"";
    get("link").placeholder="更换配对码以生成新链接";
  }
  function options(id,rows,chosen,empty) {
    const control=get(id);
    control.replaceChildren(...rows.map(r=>new Option(r.label,r.value)));
    if(!rows.length) control.add(new Option(empty,""));
    else if(rows.some(r=>r.value===chosen)) control.value=chosen;
  }
  async function run(command,args) {
    if(busy)return;
    const revision=scopeRevision;
    busy=true; setError(); controls();
    try {
      const next=await invoke("remote_access_"+command,args);
      status=next;
      if (command!=="status") {
        clearLink();
        if(next.pairing_url && active && revision===scopeRevision) get("link").value=next.pairing_url;
      }
      if(!next.running)clearLink();
      if(!next.running) {
        const [projects,sessions]=await Promise.all([invoke("project_list"),invoke("chat_sessions")]);
        options("project",projects.map(p=>({label:p.name+" · "+p.path,value:p.path})),history.state?.project?.path,"先在项目首页打开项目");
        options("session",sessions.map(s=>({label:s.title+" · "+s.id,value:String(s.id)})),String(sessions.find(s=>s.active)?.id),"没有可共享的会话");
      }
    } catch(error){setError(String(error));}
    finally {busy=false;controls();}
  }
  get("access-form").addEventListener("submit",e=>{
    e.preventDefault();
    run("start",{projectPath:get("project").value,sessionId:Number(get("session").value),port:get("port").valueAsNumber,
      publicOrigin:get("origin").value.trim()||null,allowQuestions:get("ask").checked});
  });
  for(const [id,command] of [["refresh","status"],["stop","stop"],["rotate","rotate"]]){
    get(id).addEventListener("click",()=>run(command));
  }
  get("show").addEventListener("click",()=>{
    const hidden=get("link").type==="password";
    get("link").type=hidden?"text":"password";get("show").textContent=hidden?"隐藏链接":"显示链接";
  });
  get("copy").addEventListener("click",async()=>{
    try {await navigator.clipboard.writeText(get("link").value); setError(); get("state").textContent="配对链接已复制。";}
    catch{get("link").type="text";get("link").focus();get("link").select();get("show").textContent="隐藏链接";setError("请复制所选链接。");}
  });
  document.addEventListener("kagent:settings-tab",e=>{
    active=e.detail==="remote-access";
    scopeRevision++;
    if(active)run("status");else {clearLink();controls();}
  });
  dialog.addEventListener("close",()=>{active=false;scopeRevision++;clearLink();controls();});
  controls();
})();
