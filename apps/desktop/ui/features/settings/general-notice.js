"use strict";

(() => {
  const panel = document.getElementById("general-notice-controls");
  panel.innerHTML = `<section class="settings-card" aria-labelledby="general-notice-title">
    <h3 id="general-notice-title">后台对话提醒</h3>
    <p class="setting-note">主窗口在后台或最小化时，通过任务栏提醒你查看结果。</p>
    <form><fieldset disabled>
      <div class="setting-row"><label for="notice-completed">对话完成时提醒</label><input type="checkbox" id="notice-completed"></div>
      <div class="setting-row"><label for="notice-failed">对话失败时提醒</label><input type="checkbox" id="notice-failed"></div>
      <button type="submit">保存提醒设置</button>
    </fieldset></form>
    <p id="general-notice-status" role="status"></p><button type="button" id="general-notice-retry" hidden>重新读取</button>
  </section>`;
  const form = panel.querySelector("form");
  const fields = form.querySelector("fieldset");
  const completed = document.getElementById("notice-completed");
  const failed = document.getElementById("notice-failed");
  const status = document.getElementById("general-notice-status");
  const retry = document.getElementById("general-notice-retry");
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  let busy = false;
  async function update(settings) {
    if (busy) return;
    busy = true;
    fields.disabled = true;
    retry.hidden = true;
    try {
      const saved = settings ? await invoke("save_general_notice_settings", {settings}) : await invoke("get_general_notice_settings");
      completed.checked = saved.completed;
      failed.checked = saved.failed;
      status.textContent = settings ? "提醒设置已保存。" : "";
      fields.disabled = false;
    } catch (error) {
      status.textContent = String(error);
      retry.hidden = false;
      fields.disabled = !settings;
    } finally {
      busy = false;
    }
  }
  form.addEventListener("submit", event => {
    event.preventDefault();
    if (!fields.disabled) update({completed:completed.checked, failed:failed.checked});
  });
  retry.addEventListener("click", () => update());
  document.addEventListener("kagent:settings-tab", event => { if (event.detail === "general") update(); });
})();
