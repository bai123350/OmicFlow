"use strict";
(() => {
  const panel = document.getElementById("browser-settings-panel");
  const invoke = (command, args) => window.__TAURI__.core.invoke(command, args);
  panel.innerHTML = `
    <form id="browser-form"><fieldset id="browser-fields" disabled>
      <div class="settings-card browser-card">
        <label for="browser-choice">文献链接打开方式</label><select id="browser-choice"></select>
        <label class="browser-check"><input type="checkbox" id="browser-auto"> 新科研回执到达时自动打开一条首选来源</label>
      </div>
      <div class="settings-card browser-card"><h3>禁用域名</h3>
        <p>匹配域名及其子域时阻止应用打开链接，并显示填写的原因。浏览器随后进行的跳转由浏览器管理。</p>
        <div id="browser-blocked"></div><button type="button" id="browser-add-block">添加禁用域名</button>
      </div>
      <div class="settings-card browser-card"><h3>优先域名</h3>
        <label for="browser-preferred">每行一个域名，按优先级从高到低排列。未命中时选择回执中的首个可用来源。</label>
        <textarea id="browser-preferred" rows="3" spellcheck="false" placeholder="pubmed.ncbi.nlm.nih.gov"></textarea>
      </div>
      <button type="submit" id="browser-save" class="settings-primary">保存设置</button>
    </fieldset></form>
    <p id="browser-status" role="status"></p><button type="button" id="browser-retry" hidden>重新读取</button>
    <button type="button" id="browser-reset" hidden>恢复默认设置</button>`;
  const get = id => document.getElementById("browser-" + id);
  const labels = {system:"系统默认浏览器", edge:"Microsoft Edge", chrome:"Google Chrome", firefox:"Mozilla Firefox"};
  let version = 0;
  function blockedRow(domain = "", reason = "") {
    const row = document.createElement("div");
    row.className = "browser-rule";
    const input = document.createElement("input");
    input.required = true;
    input.setAttribute("aria-label", "禁用域名");
    input.placeholder = "example.org";
    input.spellcheck = false;
    input.value = domain;
    const note = document.createElement("input");
    note.setAttribute("aria-label","禁用原因");
    note.placeholder = "原因（可选）";
    note.maxLength = 160;
    note.value = reason;
    const remove = document.createElement("button");
    remove.type = "button";
    remove.textContent = "移除";
    remove.onclick = () => { row.remove(); get("add-block").focus(); };
    row.append(input, note, remove);
    get("blocked").append(row);
    return input;
  }
  function render({settings, available}) {
    const choices = available.map(id => new Option(labels[id],id));
    if (!available.includes(settings.browser)) choices.push(new Option(labels[settings.browser] + "（未检测到）",settings.browser));
    get("choice").replaceChildren(...choices);
    get("choice").value = settings.browser;
    get("auto").checked = settings.auto_open;
    get("preferred").value = settings.preferred.join("\n");
    get("blocked").replaceChildren();
    for (const block of settings.blocked) blockedRow(block.domain, block.reason);
  }
  async function update(settings) {
    const current = ++version;
    get("fields").disabled = true;
    get("retry").hidden = true;
    get("reset").hidden = true;
    get("status").textContent = settings ? "正在保存…" : "正在读取…";
    try {
      const result = await (settings ? invoke("save_browser_settings", {settings}) : invoke("get_browser_settings"));
      if (current !== version) return;
      render(result);
      get("fields").disabled = false;
      get("status").textContent = settings ? "浏览器设置已保存。" : "";
    } catch (error) {
      if (current !== version) return;
      get("fields").disabled = !settings;
      get("status").textContent = String(error);
      get("retry").hidden = false;
      get("reset").hidden = Boolean(settings);
    }
  }
  get("form").addEventListener("submit", event => {
    event.preventDefault();
    const blocked = [...get("blocked").children].map(row => ({
      domain:row.children[0].value.trim(), reason:row.children[1].value.trim()
    }));
    const preferred = get("preferred").value.split(/\r?\n/).map(s => s.trim()).filter(Boolean);
    update({browser:get("choice").value,auto_open:get("auto").checked,blocked,preferred});
  });
  get("add-block").onclick = () => blockedRow().focus();
  get("retry").onclick = () => update();
  get("reset").onclick = () => update({browser:"system",auto_open:false,blocked:[],preferred:[]});
  document.addEventListener("kagent:settings-tab", event => { if (event.detail === "browser") update(); });
})();
