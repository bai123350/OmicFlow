"use strict";
(() => {
  const host = document.getElementById("custom-mcp-panel");
  if (!host) return;
  const project = () => history.state?.project?.path || null;
  const invoke = (command, args) => window.__TAURI__.core.invoke(command, args);
  const node = (tag, text, className) => {
    const out = document.createElement(tag);
    if (text) out.textContent = text;
    if (className) out.className = className;
    return out;
  };
  const button = (label, handler) => {
    const result = node("button", label);
    result.type = "button";
    result.onclick = handler;
    return result;
  };
  host.innerHTML = `
    <div class="profile-toolbar"><h3>项目科研连接</h3><button type="button" id="custom-mcp-add">添加连接</button></div>
    <p class="setting-note">连接受信任的 Streamable HTTP MCP 目录。选定工具并对项目启用后，研究助手可发送本轮问题中的公开检索词。</p>
    <button type="button" id="custom-mcp-source">从项目 .mcp.json 导入</button>
    <div id="custom-mcp-preview" hidden></div>
    <details class="setting-note"><summary>兼容的科研目录工具</summary>
      <p>支持 search_papers、search_articles、search_literature、search_publications、search_datasets、search_books 和 search_works。工具须声明 readOnlyHint 为 true，支持字符串参数 query，且没有其他必填参数。</p>
      <p>结果可使用 MCP 文本块，或在 structuredContent 的 records、results、items 数组中提供题名、摘要和 DOI。每次最多读取五条。</p>
    </details>
    <form id="custom-mcp-editor" hidden>
      <label>连接名称<input id="custom-mcp-title" required maxlength="80"></label>
      <label>MCP 端点<input id="custom-mcp-url" type="url" required maxlength="2048" placeholder="https://example.org/mcp" spellcheck="false"></label>
      <small class="setting-note">使用 HTTPS。本机测试支持 HTTP 数值回环地址。更改端点需要重新测试和授权。</small>
      <div class="custom-mcp-actions"><button type="submit">保存连接</button><button type="button" id="custom-mcp-cancel">取消</button></div>
    </form>
    <div id="custom-mcp-list"></div>
    <p role="status" class="research-settings-feedback" id="custom-mcp-status"></p>
    <button type="button" id="custom-mcp-refresh" hidden>重新读取连接</button>`;
  const get = name => document.getElementById("custom-mcp-" + name);
  const fieldset = node("fieldset", "", "custom-mcp-fieldset");
  fieldset.append(...Array.from(host.children));
  host.append(fieldset);
  let revision = 0, loadedPath, rows = [], busy = false, editing = null, removing = null, visible = false;
  let pendingImport = null;
  function say(message, error = false) {
    get("status").textContent = message;
    get("status").dataset.error = String(error);
  }
  function closeEditor() {
    editing = null;
    get("editor").reset();
    get("editor").hidden = true;
  }
  function editor(row) {
    editing = row;
    get("title").value = row?.title || "";
    get("url").value = row?.endpoint || "";
    get("editor").hidden = false;
    get("title").focus();
  }
  function clear() {
    revision++; loadedPath = null; rows = []; busy = false; removing = null;
    fieldset.disabled = false; get("add").disabled = true; get("source").disabled = true;
    get("preview").replaceChildren(); get("preview").hidden = true;
    closeEditor(); get("list").replaceChildren(); get("refresh").hidden = true; say("");
  }
  async function load() {
    const request = pendingImport; pendingImport = null;
    clear();
    const path = project(), generation = revision;
    if (!visible || !path) { if (visible) say("打开项目后可以配置科研连接。"); return; }
    try {
      const data = await invoke("list_custom_mcp", {projectPath:path});
      if (path !== project() || generation !== revision) return;
      rows = data; loadedPath = path; get("add").disabled = false; get("source").disabled=false; render();
      if(request?.path===path) await previewImport(request.source,request.title);
    } catch(e) {
      if (generation !== revision) return;
      say(String(e), true); get("refresh").hidden = false;
    }
  }
  async function previewImport(source, title) {
    const path=loadedPath, generation=revision;
    if(!visible || !path || path!==project() || busy) return;
    const area=get("preview");
    area.hidden=true; area.replaceChildren(); busy=true; fieldset.disabled=true; say("");
    try {
      const result=await invoke("preview_mcp_import",{projectPath:path,source});
      if(path!==project() || generation!==revision) return;
      const options=node("fieldset","","custom-mcp-tools");
      options.append(node("legend","预览 · "+title),node("p","选择要保存为本项目独立连接的端点。导入后可测试连接并授权工具。","setting-note"));
      const choices=[];
      const confirm=button("确认导入所选连接",async()=>{
        if (busy || generation!==revision || path!==project()) return;
        busy=true;fieldset.disabled=true;
        try{
          const count=await invoke("apply_mcp_import",{projectPath:path,source,revision:result.revision,
            selected:choices.filter(item=>item.input.checked && !item.input.disabled).map(item=>item.index)});
          if(generation!==revision || path!==project())return;
          await load();if(path===project() && visible) say("已导入 "+count+" 个连接，均为未启用。");
        }catch(e){if(generation===revision && path===project()) say(String(e),true);}
        finally{if(generation===revision){busy=false;fieldset.disabled=false;}}
      });
      confirm.disabled=true;
      result.entries.forEach((entry,index)=>{
        const label=node("label"), input=node("input");input.type="checkbox";input.disabled=Boolean(entry.issue);
        const text=node("span",entry.name);
        if(entry.endpoint)text.append(node("small",entry.endpoint,"settings-path"));
        if(entry.issue)text.append(node("small",entry.issue,"setting-note"));
        choices.push({input,index});
        input.onchange=()=>{confirm.disabled=!choices.some(o=>o.input.checked&&!o.input.disabled);};
        label.append(input,text);options.append(label);
      });
      if(!result.entries.length)options.append(node("p","此来源没有 MCP 声明。","setting-note"));
      const actions=node("div","","custom-mcp-actions");
      actions.append(confirm,button("重新预览",()=>previewImport(source,title)),button("取消导入",()=>{area.replaceChildren();area.hidden=true;}));
      options.append(actions);area.append(options);area.hidden=false;
      area.scrollIntoView({block:"nearest"});
    }catch(e){if(path===project() && generation===revision)say(String(e),true);}
    finally{if(generation===revision){busy=false;fieldset.disabled=false;}}
  }
  async function act(command, row, extra, message) {
    const path = loadedPath, generation = revision;
    if (!path || path !== project() || busy || !visible) return;
    busy = true; fieldset.disabled = true; say(command === "test_custom_mcp" ? "正在测试连接并读取工具…" : "");
    try {
      const result = await invoke(command, {projectPath:path, id:row?.id ?? null, revision:row?.revision ?? null, ...extra});
      if (path !== project() || generation !== revision) return;
      if (command === "remove_custom_mcp") rows = rows.filter(item => item.id !== row.id);
      else if (row) rows = rows.map(item => item.id === row.id ? result : item);
      else rows.push(result);
      closeEditor(); removing = null; render(); say(message); get("refresh").hidden = true;
    } catch(e) {
      if (path === project() && generation === revision) { say(String(e), true); get("refresh").hidden = false; }
    } finally {
      if (generation === revision) {busy = false; fieldset.disabled = false;}
    }
  }
  function approvals(row, card) {
    if (!row.tools.length) return;
    const area = node("fieldset", "", "custom-mcp-tools");
    area.append(node("legend", "工具授权"));
    const choices = [];
    for (const tool of row.tools) {
      const label = node("label");
      const control = node("input"); control.type = "checkbox"; control.value = tool.name;
      control.checked = row.approved.includes(tool.name); control.disabled = !tool.eligible;
      choices.push(control);
      const summary = node("span", tool.name);
      const note = [tool.eligible ? "" : "不支持此工具的操作或参数", tool.description].filter(Boolean).join(" · ");
      if (note) summary.append(node("small", note, "setting-note"));
      label.append(control, summary); area.append(label);
    }
    const enabled = node("input"); enabled.type = "checkbox"; enabled.checked = row.enabled;
    enabled.dataset.customMcpEnabled = "";
    const label = node("label"); label.append(enabled, node("span", "在本项目启用所选工具"));
    const save = button("应用工具授权", () => act("set_custom_mcp_tools", row, {
      approved:choices.filter(c => c.checked && !c.disabled).map(c => c.value), enabled:enabled.checked
    }, "已更新此项目的工具授权。"));
    area.append(label, save); card.append(area);
  }
  function credential(row, card) {
    const detail = node("details"); detail.append(node("summary", row.has_token ? "Bearer 凭据 · 已保存" : "配置 Bearer 凭据"));
    const label = node("label", "Windows 凭据管理器");
    const token = node("input"); token.type = "password"; token.maxLength = 2048; token.autocomplete = "new-password";
    label.append(token);
    const buttons = node("div", "", "custom-mcp-actions");
    buttons.append(button("保存凭据", () => {
      if (!token.value) {say("请输入此 MCP 端点的 Bearer 凭据。", true); return;}
      const value = token.value; token.value = "";
      act("set_custom_mcp_token", row, {token:value}, "已保存凭据，请重新测试连接并授权。");
    }));
    if (row.has_token) buttons.append(button("清除凭据", () => act("set_custom_mcp_token", row, {token:null}, "已清除凭据。")));
    detail.ontoggle = () => {if (!detail.open) token.value = "";};
    detail.append(label, buttons); card.append(detail);
  }
  function render() {
    const cards = rows.map(row => {
      const card = node("article", "", "profile-connection");
      card.dataset.customMcp = row.id;
      card.append(node("h4", row.title), node("p", row.endpoint, "settings-path"),
        node("p", row.enabled ? "已启用 · " + row.approved.length + " 项授权" : "未启用", "setting-note"));
      const actions = node("div", "", "custom-mcp-actions");
      actions.append(button("测试连接", () => act("test_custom_mcp", row, {}, "已读取工具目录。")),
        button("编辑", () => editor(row)));
      if (removing === row.id) actions.append(button("确认移除", () => act("remove_custom_mcp", row, {}, "已移除此项目连接。")),
        button("取消移除", () => {removing = null; render();}));
      else actions.append(button("移除", () => {removing = row.id; render();}));
      card.append(actions); approvals(row, card); credential(row, card); return card;
    });
    get("list").replaceChildren(...cards);
    if (!cards.length) get("list").append(node("p", "此项目尚未添加科研连接。", "setting-note"));
  }
  get("add").onclick = () => editor(null);
  get("source").onclick=()=>previewImport({kind:"project"},"项目 .mcp.json");
  window.KagentMcpImports={openPlugin(key,title){
    const path=project();if(!path) return;
    pendingImport={source:{kind:"plugin",key},title,path};
    window.KagentSettings.open("mcp");
  }};
  get("cancel").onclick = closeEditor;
  get("editor").onsubmit = event => {
    event.preventDefault();
    act("save_custom_mcp", editing, {title:get("title").value.trim(), url:get("url").value.trim()}, "已保存连接。");
  };
  get("refresh").onclick = load;
  document.addEventListener("kagent:settings-tab", e => {
    visible = e.detail === "mcp";
    if (visible) load(); else clear();
  });
  document.getElementById("workspace-settings")?.addEventListener("close", () => {visible = false; clear();});
  for (const event of ["kagent:project-opened","kagent:workspace-left"]) {
    document.addEventListener(event, () => visible ? load() : clear());
  }
})();
