"use strict";

(() => {
  const panel = document.getElementById("storage-tools-panel");
  const get = id => document.getElementById(`storage-${id}`);
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  const numbers = new Intl.NumberFormat(document.documentElement.lang || "zh-CN", {maximumFractionDigits:1});
  panel.innerHTML = `<div class="storage-toolbar"><button type="button" id="storage-refresh">重新统计</button><p id="storage-status" role="status"></p></div>
    <div class="settings-card-grid">
      <section class="settings-card"><h3>应用数据</h3><p id="storage-app-path" class="settings-path"></p>
        <strong id="storage-app-size">—</strong><p id="storage-app-details" class="setting-note"></p></section>
      <section class="settings-card"><h3>当前项目</h3><p id="storage-project-path" class="settings-path"></p>
        <strong id="storage-project-size">—</strong><p id="storage-project-details" class="setting-note"></p></section>
      <section class="settings-card"><h3>会话数据库</h3><p id="storage-db-details" class="setting-note"></p>
        <button type="button" id="storage-compact">整理数据库</button></section>
      <section class="settings-card"><h3>历史用量记录</h3><p id="storage-usage-details" class="setting-note"></p>
        <label for="storage-retention">保留最近</label>
        <div class="storage-toolbar"><select id="storage-retention"><option value="month">30 天</option><option value="quarter">90 天</option><option value="year">365 天</option></select>
        <button type="button" id="storage-preview">预览清理</button></div>
        <div id="storage-confirm-panel" hidden><p id="storage-preview-details"></p><div class="storage-toolbar">
          <button type="button" id="storage-delete">确认清理用量</button><button type="button" id="storage-cancel">取消</button>
        </div></div></section>
    </div>`;

  let busy = false;
  let preview;
  const message = (text, isError = false) => {
    get("status").dataset.error = String(isError);
    get("status").textContent = text;
  };

  function readableSize(bytes) {
    const scales = ["B", "KiB", "MiB", "GiB", "TiB"];
    let index = 0;
    while (bytes >= 1024 && index < scales.length - 1) { bytes /= 1024; index += 1; }
    return `${numbers.format(bytes)} ${scales[index]}`;
  }

  function renderMeasure(prefix, measure) {
    get(`${prefix}-size`).textContent = measure ? `${measure.partial ? "至少 " : ""}${readableSize(measure.bytes)}` : "—";
    const details = measure ? [`${numbers.format(measure.files)} 个文件`] : ["尚未打开项目。"];
    if (measure?.skipped_links) details.push(`跳过 ${numbers.format(measure.skipped_links)} 个链接`);
    if (measure?.unreadable) details.push(`${numbers.format(measure.unreadable)} 项无法读取`);
    get(`${prefix}-details`).textContent = details.join(" · ");
  }

  async function read() {
    const project = history.state?.project?.path || null;
    const data = await invoke("read_storage_overview", {projectPath:project});
    get("app-path").textContent = data.app_path;
    get("project-path").textContent = project || "";
    renderMeasure("app", data.app);
    renderMeasure("project", data.project);
    get("db-details").textContent = `${numbers.format(data.conversations)} 个会话。整理可回收数据库空闲页。`;
    get("usage-details").textContent = `${numbers.format(data.usage_calls)} 条模型请求记录。清理范围按本机日期计算。`;
  }

  function dismiss() {
    preview = undefined;
    get("confirm-panel").hidden = true;
  }

  async function perform(activity, work) {
    if (busy) return;
    busy = true;
    const buttons = panel.querySelectorAll("button,select");
    for (const button of buttons) button.disabled = true;
    message(activity);
    try {
      message(await work() || "");
    } catch (error) {
      message(String(error), true);
    } finally {
      busy = false;
      for (const button of buttons) button.disabled = false;
    }
  }

  const refresh = () => perform("正在统计本机文件…", read);
  get("refresh").addEventListener("click", refresh);
  get("compact").addEventListener("click", () => perform("正在整理会话数据库…", async () => {
    await invoke("compact_conversation_database");
    await read();
    return "数据库已整理。";
  }));
  get("cancel").addEventListener("click", dismiss);
  get("retention").addEventListener("change", dismiss);
  get("preview").addEventListener("click", () => perform("正在检查历史用量…", async () => {
    dismiss();
    const selection = get("retention").value;
    const result = await invoke("preview_storage_cleanup", {retention:selection});
    if (!result.calls) return "这个日期之前没有用量记录。";
    preview = {retention:selection, preview:result};
    get("preview-details").textContent = `${result.before} 之前的 ${numbers.format(result.calls)} 条用量记录将被清理。`;
    get("confirm-panel").hidden = false;
  }));
  get("delete").addEventListener("click", () => perform("正在清理用量记录…", async () => {
    if (!preview) return;
    const request = preview;
    dismiss();
    const removed = await invoke("apply_storage_cleanup", request);
    await read();
    return `已清理 ${numbers.format(removed)} 条用量记录。`;
  }));
  document.addEventListener("kagent:settings-tab", event => { if (event.detail === "storage") refresh(); });
})();
