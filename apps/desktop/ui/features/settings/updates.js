"use strict";

(() => {
  const get = id => document.getElementById(id);
  const auto = get("updates-auto");
  const check = get("updates-check");
  const download = get("updates-download");
  const install = get("updates-install");
  const note = get("updates-feedback");
  const chat = get("chat-question");
  const pref = "kagent.preferences.check-app-updates";
  let state;
  let busy = false;
  let entered = false;
  let installing = false;
  try { auto.checked = localStorage.getItem(pref) === "true"; } catch { /* Session-only preference. */ }

  function render() {
    const phase = state?.phase;
    const ready = phase === "downloaded";
    const available = phase === "available";
    const configured = Boolean(phase) && phase !== "unconfigured";
    get("updates-version").textContent = state?.current_version || "—";
    const labels = {
      unconfigured:state?.detail || "此构建尚未配置发布通道",
      idle:"可以检查新版本",
      up_to_date:"已是最新版本",
      available:`发现新版本 ${state?.version}`,
      downloaded:`版本 ${state?.version} 已下载并通过签名验证`,
    };
    get("updates-channel").textContent = labels[phase] || "等待读取版本信息";
    get("updates-notes").textContent = state?.notes || "";
    get("updates-release").hidden = !(state?.notes && (ready || available));
    get("updates-install-info").hidden = !ready;
    get("updates-install-info").textContent = chat.readOnly
      ? "当前对话正在处理。结束后可以安装更新。"
      : "安装会关闭桌面工作台。请先保存草稿。";
    auto.disabled = !configured || busy;
    check.hidden = ready || phase === "unconfigured";
    check.disabled = busy;
    download.hidden = !available;
    download.disabled = busy;
    install.hidden = !ready;
    install.disabled = busy || chat.readOnly || installing;
    get("updates-indicator").hidden = !(available || ready);
  }

  async function invoke(command, message, args) {
    if (busy) return false;
    busy = true;
    note.textContent = message;
    note.dataset.error = "false";
    render();
    try {
      state = await window.__TAURI__.core.invoke(command, args);
      note.textContent = command === "install_app_update" ? "正在启动安装程序…" : "";
      installing = command === "install_app_update";
      return true;
    } catch (error) {
      note.textContent = String(error);
      note.dataset.error = "true";
      return false;
    } finally {
      busy = false;
      render();
    }
  }
  const load = () => invoke("get_app_update_status", "正在读取版本信息…");
  const checkNow = () => invoke("check_app_update", "正在检查发布通道…");

  check.addEventListener("click", async () => {
    if (!state && !(await load())) return;
    if (state.phase !== "unconfigured") await checkNow();
  });
  download.addEventListener("click", () => {
    if (state?.phase === "available") invoke("download_app_update", "正在下载并验证签名…", {version:state.version});
  });
  install.addEventListener("click", () => {
    if (state?.phase === "downloaded" && !chat.readOnly && !installing) {
      invoke("install_app_update", "正在准备安装…", {version:state.version});
    }
  });
  auto.addEventListener("change", () => {
    try { localStorage.setItem(pref, String(auto.checked)); }
    catch { note.textContent = "偏好未能保存到本机。"; }
  });
  document.addEventListener("kagent:settings-tab", e => {
    if (e.detail === "updates" && !busy) load();
  });
  document.addEventListener("kagent:project-opened", async () => {
    if (entered) return;
    entered = true;
    if (auto.checked && await load() && state.phase === "idle") await checkNow();
  });
  new MutationObserver(() => { if (state?.phase === "downloaded") render(); })
    .observe(chat, {attributes:true, attributeFilter:["readonly"]});
})();
