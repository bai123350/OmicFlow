"use strict";

(() => {
  const panel = document.getElementById("plan-sources");
  const items = document.getElementById("plan-source-items");
  const kinds = {literature:"本机书目", metrics:"实验指标", join:"汇总验收"};
  const logStates = {pending:"等待采集", tracking:"采集中", complete:"采集完成", unavailable:"暂时无法读取"};
  const rows = new Map();
  let task;

  function element(tag, text) {
    const el = document.createElement(tag);
    el.textContent = text;
    return el;
  }
  function hide() {
    task = null;
    rows.clear();
    items.replaceChildren();
    panel.hidden = true;
  }
  function fill(details, source) {
    const summary = element("summary", [
      "步骤 " + source.ordinal, source.host || kinds[source.kind],
      source.verified ? "已核验" : "待核验"
    ].filter(Boolean).join(" · "));
    const content = document.createElement("div");
    const binding = [
      source.workdir && "工作目录 " + source.workdir,
      source.operation && "操作 " + source.operation,
      source.exit_code != null && "退出码 " + source.exit_code
    ].filter(Boolean);
    if (binding.length) content.append(element("code", binding.join("\n")));
    if (source.checks?.length) {
      const criteria = document.createElement("ul");
      for (const check of source.checks) {
        criteria.append(element("li", (check.verified ? "通过 · " : "待核验 · ") + check.label));
      }
      content.append(element("h4","验收清单"), criteria);
    }
    if (source.evidence) {
      content.append(element("h4","原始证据"), source.kind === "literature"
        ? window.KagentChat.literatureAnswer(source.evidence, new Set(source.source_urls || []))
        : element("pre", source.evidence));
    }
    if (source.operation) {
      content.append(element("h4","关键日志"));
      const status = [logStates[source.log_status] || source.log_status, source.log_detail,
        source.dropped > 0 && `中段省略 ${source.dropped} 条`].filter(Boolean);
      if (status.length) content.append(element("small", status.join(" · ")));
      for (const finding of source.findings || []) {
        const range = Number.isFinite(finding.offset) && Number.isFinite(finding.end)
          ? `[${finding.offset}, ${finding.end})` : "";
        content.append(element("small", [finding.stream,finding.kind,range].filter(Boolean).join(" · ")),
          element("pre", finding.excerpt));
      }
      if (!source.findings?.length) content.append(element("p","暂无已记录的关键行。"));
    }
    details.replaceChildren(summary, content);
  }
  function show(plan) {
    if (task !== plan.task_id) hide();
    task = plan.task_id;
    const sources = plan.provenance || [];
    panel.hidden = !sources.length;
    const visible = new Set(sources.map(s => s.ordinal));
    for (const [id,row] of rows) {
      if (!visible.has(id)) { row.details.remove(); rows.delete(id); }
    }
    for (const source of sources) {
      let row = rows.get(source.ordinal);
      if (!row) {
        row = {details:document.createElement("details")};
        rows.set(source.ordinal,row);
        row.details.id = "plan-source-" + source.ordinal;
        items.append(row.details);
      }
      const snapshot = JSON.stringify(source);
      if (snapshot !== row.snapshot) {
        const focused = row.details.contains(document.activeElement);
        fill(row.details, source);
        row.snapshot = snapshot;
        if (focused) row.details.firstElementChild.focus({preventScroll:true});
      }
    }
  }
  function link(id, label) {
    const button = element("button", label);
    button.type = "button";
    button.className = "plan-source-link";
    button.setAttribute("aria-controls", "plan-source-" + id);
    button.title = "查看步骤 " + id + " 的证据和验收清单";
    button.onclick = () => {
      const row = rows.get(id);
      if (!row) return;
      row.details.open = true;
      row.details.firstElementChild.focus({preventScroll:true});
      row.details.scrollIntoView({block:"nearest"});
    };
    return button;
  }
  function reportLinks(plan) {
    return (line,index) => {
      const id = plan.report_sources?.[index];
      if (rows.has(id)) return link(id,line);
    };
  }
  window.OmicFlowProvenance = {show, hide, reportLinks, link};
})();
