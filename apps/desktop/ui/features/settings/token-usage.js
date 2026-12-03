"use strict";

(() => {
  const get = id => document.getElementById(id);
  const invoke = (period) => window.__TAURI__.core.invoke("read_token_usage", {period});
  const period = get("token-usage-period");
  const refresh = get("token-usage-refresh");
  const status = get("token-usage-status");
  const summary = get("token-usage-summary");
  const daily = get("token-usage-days");
  const models = get("token-usage-models");
  const formatter = new Intl.NumberFormat(document.documentElement.lang || "zh-CN");
  const number = value => formatter.format(value);
  const token = (row, field) => row.reported_calls ? number(row[field]) : "—";
  let request = 0;

  function textElement(tag, text, className) {
    const element = document.createElement(tag);
    if (text) element.textContent = text;
    if (className) element.className = className;
    return element;
  }

  function stat(label, value) {
    const item = textElement("div");
    item.append(textElement("dt", label), textElement("dd", value));
    return item;
  }

  function render(report) {
    const {totals} = report;
    summary.replaceChildren(
      stat("模型请求", number(totals.calls)),
      stat("输入 Token", token(totals, "input")),
      stat("输出 Token", token(totals, "output")),
      stat("缓存命中 Token", token(totals, "cached"))
    );
    const rows = report.recent_days.slice().reverse();
    const maximum = Math.max(1, ...rows.map(row => row.input + row.output));
    daily.replaceChildren(...rows.map(row => {
      const item = textElement("li");
      const day = textElement("time", row.day);
      day.dateTime = row.day;
      const bar = textElement("span", null, "usage-bar");
      bar.setAttribute("aria-hidden", "true");
      const input = textElement("span", null, "usage-input");
      const output = textElement("span", null, "usage-output");
      input.style.width = `${row.input * 100 / maximum}%`;
      output.style.width = `${row.output * 100 / maximum}%`;
      bar.append(input, output);
      const caption = row.reported_calls ?
        `${number(row.input)} 输入 · ${number(row.output)} 输出` : "未返回 Token";
      item.append(day, bar, textElement("span", caption, "usage-count"));
      return item;
    }));
    models.replaceChildren(...report.models.map(row => {
      const item = textElement("tr");
      const title = textElement("th", row.model);
      title.scope = "row";
      title.append(textElement("small", `${row.provider} · ${number(row.reported_calls)} / ${number(row.calls)} 次返回用量`));
      item.append(title, textElement("td", number(row.calls)), textElement("td", token(row, "input")),
        textElement("td", token(row, "output")), textElement("td", token(row, "cached")));
      return item;
    }));
    get("token-usage-breakdown").hidden = !totals.calls;
    status.textContent = totals.calls ?
      `${number(totals.reported_calls)} / ${number(totals.calls)} 次请求返回了 Token 数据。` :
      "这个范围内还没有记录到模型请求。";
  }

  async function load() {
    const current = ++request;
    status.dataset.error = "false";
    status.textContent = "正在读取本机用量…";
    refresh.disabled = true;
    try {
      const report = await invoke(period.value);
      if (current === request) render(report);
    } catch (error) {
      if (current !== request) return;
      summary.replaceChildren();
      get("token-usage-breakdown").hidden = true;
      status.dataset.error = "true";
      status.textContent = String(error);
    } finally {
      if (current === request) refresh.disabled = false;
    }
  }

  period.addEventListener("change", load);
  refresh.addEventListener("click", load);
  document.addEventListener("kagent:settings-tab", event => { if (event.detail === "usage") load(); });
})();
