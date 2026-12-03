"use strict";

(() => {
  const get = id => document.getElementById(id);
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
  let workspace = null;
  let session = null;
  let page = 0;
  let workspacePage = 0;
  let sessionPage = 0;
  const drill = document.createElement("section");
  drill.className = "settings-card usage-drill";
  drill.setAttribute("aria-labelledby", "usage-drill-title");
  drill.innerHTML = `<div id="usage-breadcrumb" class="usage-toolbar" aria-label="用量范围"></div>
    <h3 id="usage-drill-title">按项目查看</h3><ul id="usage-groups"></ul>
    <div id="usage-pages" class="usage-toolbar" hidden><button id="usage-prev" type="button">上一页</button>
    <span id="usage-page"></span><button id="usage-next" type="button">下一页</button></div>`;
  get("token-usage-breakdown").before(drill);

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

  function button(label, activate) {
    const item = textElement("button", label);
    item.type = "button";
    item.addEventListener("click", activate);
    return item;
  }

  function renderLocation() {
    const crumbs = get("usage-breadcrumb");
    crumbs.replaceChildren();
    if (workspace) {
      crumbs.append(button("全部项目", () => {
        workspace = null;
        session = null;
        page = workspacePage;
        load();
      }));
      const label = workspace.path || workspace.label;
      if (session) {
        crumbs.append(button(label, () => {
          session = null;
          page = sessionPage;
          load();
        }), textElement("span", `会话 ${session}`));
      } else {
        crumbs.append(textElement("span", label));
      }
    }
    get("usage-drill-title").textContent = session ? `会话 ${session} 的明细` : workspace ? "按会话查看" : "按项目查看";
  }

  function openGroup(group) {
    if (group.kind === "workspace") {
      workspacePage = page;
      workspace = group;
      session = null;
    } else {
      sessionPage = page;
      session = group.id;
    }
    page = 0;
    load();
  }

  function renderGroups(report) {
    const list = get("usage-groups");
    list.replaceChildren();
    for (const group of report.groups || []) {
      const row = textElement("li");
      const isProject = group.kind === "workspace";
      const label = isProject ? group.label : group.id ? `会话 ${group.id}` : "未记录会话归属";
      const open = isProject || group.id ? button(label, () => openGroup(group)) : textElement("strong", label);
      const meta = textElement("small", `${number(group.calls)} 次请求 · 输入 ${token(group, "input")} · 输出 ${token(group, "output")}`);
      row.append(open, meta);
      if (isProject && group.path) row.append(textElement("small", group.path, "usage-path"));
      list.append(row);
    }
    if (session) {
      const remote = report.totals.remote_calls || 0;
      list.append(textElement("li", `此项目与会话共有 ${number(report.totals.calls)} 次模型请求，其中 ${number(remote)} 次来自浏览器配对问答。`));
    } else if (!list.childElementCount) {
      list.append(textElement("li", "此范围内没有记录。"));
    }
    get("usage-pages").hidden = Boolean(session) || (!page && !report.more);
    get("usage-prev").disabled = page === 0;
    get("usage-next").disabled = !report.more;
    get("usage-page").textContent = `第 ${number(page + 1)} 页`;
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
    renderGroups(report);
    status.textContent = totals.calls ?
      `${number(totals.reported_calls)} / ${number(totals.calls)} 次请求返回了 Token 数据。` :
      "这个范围内还没有记录到模型请求。";
  }

  async function load() {
    const current = ++request;
    status.dataset.error = "false";
    status.textContent = "正在读取本机用量…";
    refresh.disabled = true;
    summary.replaceChildren();
    get("token-usage-breakdown").hidden = true;
    renderLocation();
    get("usage-pages").hidden = true;
    get("usage-groups").replaceChildren();
    try {
      const selection = {workspace: workspace?.key ?? null, session_id: session, page};
      const report = await window.__TAURI__.core.invoke("read_token_usage", {period: period.value, selection});
      if (current === request) render(report);
    } catch (error) {
      if (current !== request) return;
      summary.replaceChildren();
      get("token-usage-breakdown").hidden = true;
      get("usage-groups").replaceChildren(textElement("li", "暂时无法读取用量明细。"));
      status.dataset.error = "true";
      status.textContent = String(error);
    } finally {
      if (current === request) refresh.disabled = false;
    }
  }

  get("usage-prev").addEventListener("click", () => {
    page--;
    load();
  });
  get("usage-next").addEventListener("click", () => {
    page++;
    load();
  });
  period.addEventListener("change", () => {
    page = workspacePage = sessionPage = 0;
    load();
  });
  refresh.addEventListener("click", load);
  document.addEventListener("kagent:settings-tab", event => { if (event.detail === "usage") load(); });
})();
