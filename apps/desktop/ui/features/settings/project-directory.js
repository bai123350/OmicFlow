"use strict";

(() => {
  const panel = document.getElementById("project-directory-default-controls");
  panel.innerHTML = `<section class="settings-card" aria-labelledby="project-directory-default-title">
    <h3 id="project-directory-default-title">新建项目位置</h3>
    <form><fieldset disabled>
      <label for="project-default-path">默认父文件夹</label>
      <div class="setting-row"><input id="project-default-path" type="text" spellcheck="false" placeholder="选择或输入本机目录" aria-describedby="project-default-help">
        <button type="button" id="project-default-browse">浏览</button></div>
      <p class="setting-note" id="project-default-help">新建项目时自动填入此位置，仍可为每个项目更换文件夹。</p>
      <div class="research-setting-actions"><button type="submit">保存位置</button>
        <button type="button" id="project-default-clear">清除默认位置</button></div>
    </fieldset></form>
    <p id="project-default-status" role="status"></p><button type="button" id="project-default-retry" hidden>重新读取</button>
  </section>`;
  const form = panel.querySelector("form");
  const fields = form.querySelector("fieldset");
  const input = panel.querySelector("#project-default-path");
  const status = panel.querySelector("#project-default-status");
  const retry = panel.querySelector("#project-default-retry");
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  let busy = false;
  async function update(action, path) {
    if (busy) return;
    busy = true;
    fields.disabled = true;
    retry.hidden = true;
    try {
      if (action === "browse") {
        const picked = await invoke("select_project_folder", {
          initialDirectory:input.value || undefined, language:window.KagentLocale.language,
        });
        if (picked) {
          input.value = picked;
          status.textContent = "保存后应用此位置。";
        }
      } else {
        const value = action === "save" ? await invoke("save_project_directory_default", {path}) : await invoke("get_project_directory_default");
        input.value = value.path || "";
        if (value.path && !value.available) status.textContent = "已保存的目录当前不可用，请更换位置。";
        else if (action === "save") status.textContent = value.path ? "默认位置已保存。" : "已清除默认位置。";
        else status.textContent = "";
      }
      fields.disabled = false;
    } catch (error) {
      fields.disabled = action === "load";
      status.textContent = String(error);
      retry.hidden = false;
    } finally {
      busy = false;
    }
  }
  form.addEventListener("submit", event => {
    event.preventDefault();
    if (!fields.disabled) update("save", input.value.trim() || null);
  });
  panel.querySelector("#project-default-clear").addEventListener("click", () => update("save", null));
  panel.querySelector("#project-default-browse").addEventListener("click", () => update("browse"));
  retry.addEventListener("click", () => update("load"));
  document.addEventListener("kagent:settings-tab", event => { if (event.detail === "general") update("load"); });
})();
