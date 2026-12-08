"use strict";
(() => {
  const panel = document.getElementById("acp-panel");
  if (!panel) return;
  panel.innerHTML = `
    <p class="section-intro">使用已安装的 ACP v1 适配器进行文本对话。OmicFlow 自动拒绝工具授权。测试连接或发送消息时，适配器以当前系统用户身份运行，请选择信任的程序。</p>
    <div class="profile-toolbar"><h3>已配置的外部 Agent</h3><button type="button" id="acp-add">添加外部 Agent</button></div>
    <div id="acp-list"></div>
    <form id="acp-form" hidden>
      <h3 id="acp-editor-title">添加外部 Agent</h3>
      <label for="acp-name">名称</label><input id="acp-name" maxlength="80" required>
      <label for="acp-command">启动程序</label><input id="acp-command" maxlength="2048" required spellcheck="false" aria-describedby="acp-command-hint">
      <small id="acp-command-hint" class="setting-note">填写可执行文件的完整路径，或填写 node 以使用本机环境中配置的 Node。</small>
      <label for="acp-args">启动参数（每行一项）</label>
      <textarea id="acp-args" rows="4" spellcheck="false" placeholder="例如本机 ACP 适配器脚本的完整路径"></textarea>
      <small class="setting-note">包含空格的文件路径占一整行。请在适配器中完成登录，将凭据保存在适配器中。</small>
      <div class="acp-actions"><button type="submit" class="settings-primary">保存</button><button type="button" id="acp-cancel">取消</button></div>
    </form>
    <p id="acp-feedback" class="research-settings-feedback" role="status"></p>
    <button type="button" id="acp-refresh" hidden>重新读取外部 Agent</button>`;
  const get = id => document.getElementById("acp-" + id);
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  const form = get("form");
  let profiles = [];
  let editing = null;
  let deleting = null;
  let busy = false;

  function feedback(message, error = false) {
    get("feedback").textContent = message;
    get("feedback").dataset.error = String(error);
  }
  function button(label, onClick) {
    const node = document.createElement("button");
    node.type = "button";
    node.textContent = label;
    node.onclick = onClick;
    return node;
  }
  function closeEditor() {
    form.hidden = true;
    editing = null;
  }
  function edit(profile) {
    deleting = null;
    render();
    editing = profile;
    get("editor-title").textContent = profile ? "编辑外部 Agent" : "添加外部 Agent";
    get("name").value = profile?.name || "";
    get("command").value = profile?.command || "";
    get("args").value = profile?.args.join("\n") || "";
    feedback("");
    form.hidden = false;
    get("name").focus();
  }
  async function perform(operation) {
    if (busy) return;
    busy = true;
    panel.querySelectorAll("button,input,textarea").forEach(node => { node.disabled = true; });
    try {
      await operation();
      get("refresh").hidden = true;
    } catch (error) {
      feedback(String(error), true);
      get("refresh").hidden = false;
    } finally {
      busy = false;
      panel.querySelectorAll("button,input,textarea").forEach(node => { node.disabled = false; });
    }
  }
  function use(profile) {
    try {
      if (document.body.dataset.view === "home") window.KagentNavigation.openWorkspace();
      window.KagentChat.attachAssistant({kind:"acp", id:profile.id, title:profile.name});
      document.getElementById("workspace-settings").close();
      document.getElementById("chat-question").focus();
    } catch (error) { feedback(String(error), true); }
  }
  function render() {
    const list = get("list");
    list.replaceChildren(...profiles.map(profile => {
      const card = document.createElement("article");
      card.className = "profile-connection";
      card.dataset.acpProfile = profile.id;
      const name = document.createElement("h4");
      name.textContent = profile.name;
      name.translate = false;
      const command = document.createElement("p");
      command.className = "settings-path";
      command.textContent = [profile.command, ...profile.args].join("\n");
      const actions = document.createElement("div");
      actions.className = "acp-actions";
      actions.append(button("用于对话", () => use(profile)), button("测试连接", () => perform(async () => {
        feedback("正在启动 " + profile.name + " 并协商协议…");
        const peer = await invoke("test_acp_agent", {id:profile.id});
        const auth = peer.auth_methods?.length ? " · 支持的登录方式：" + peer.auth_methods.join("、") : "";
        feedback((peer.name || profile.name) + " 已完成 ACP v1 握手" + auth);
      })), button("编辑", () => edit(profile)));
      if (deleting === profile.id) {
        actions.append(button("确认删除", () => perform(async () => {
          await invoke("delete_acp_agent", {previous:profile});
          profiles = profiles.filter(p => p.id !== profile.id);
          deleting = null;
          closeEditor();
          render();
          feedback("外部 Agent 已删除。");
        })), button("取消删除", () => { deleting = null; render(); }));
      } else {
        actions.append(button("删除", () => { deleting = profile.id; render(); }));
      }
      card.append(name, command, actions);
      return card;
    }));
    if (!profiles.length) {
      const empty = document.createElement("p");
      empty.className = "setting-note";
      empty.textContent = "尚未添加外部 Agent。";
      list.append(empty);
    }
  }
  function load() {
    return perform(async () => {
      profiles = await invoke("list_acp_agents");
      closeEditor();
      deleting = null;
      render();
      feedback("");
    });
  }
  get("add").onclick = () => edit(null);
  get("cancel").onclick = () => { closeEditor(); get("add").focus(); };
  get("refresh").onclick = load;
  form.onsubmit = event => {
    event.preventDefault();
    if (!form.reportValidity()) return;
    perform(async () => {
      const args = get("args").value.split(/\r?\n/).filter(line => line.length);
      const saved = await invoke("save_acp_agent", {name:get("name").value, command:get("command").value, args, previous:editing});
      const index = profiles.findIndex(profile => profile.id === saved.id);
      if (index >= 0) profiles[index] = saved;
      else profiles.push(saved);
      closeEditor();
      render();
      feedback("外部 Agent 已保存。");
    });
  };
  const open = () => window.KagentSettings.open("acp");
  window.KagentAcp = {open};
  document.getElementById("choose-acp")?.addEventListener("click", open);
  document.addEventListener("kagent:settings-tab", event => { if (event.detail === "acp") load(); });
})();
