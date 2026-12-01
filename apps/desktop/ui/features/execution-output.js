"use strict";

(() => {
  const sources = new Set(["model", "skill", "research", "local", "powershell"]);

  function sourceOf(source, label, tool) {
    if (sources.has(source)) return source;
    // Saved traces from older desktop versions only have a display label.
    if (label === "加载科研技能") return "skill";
    if (/^(?:分析对话请求|整理科研答复|阅读论文材料|筛选论文|审阅书目结果|核对研究计划|模型回复)(?: · |$)/u.test(label)) return "model";
    if (label === tool?.label || /(?: MCP(?: · |$)|^Crossref(?: · |$)|^文献目录盘点 · )/u.test(label)) return "research";
    return "local";
  }

  function stateOf(entry, source, tool) {
    if (entry.state !== "succeeded" || source !== "research" || entry.source) return entry.state;
    const output = (entry.output || "").trim();
    if ((!output && tool?.label === entry.label && tool.status === "no_results") ||
        /^(?:检索词 · [^\n]+\n)?(?:文献工具没有返回匹配资料。|PubMed 文献检索 · 共 0 条匹配，本次显示 0 条)$/u.test(output)) return "no_results";
    return entry.state;
  }

  function mark(role, text) {
    const span = document.createElement("span");
    span.dataset.outputRole = role;
    span.textContent = text;
    return span;
  }

  function appendLine(fragment, line, source, state) {
    if (source === "research") {
      const query = /^((?:检索词|PMID) · )(.*)$/u.exec(line);
      if (query) {
        fragment.append(query[1], mark("query", query[2]));
        return;
      }
      const citation = /^(\[\d+\]|\d+\.|PMID [1-9]\d*|DOI[： ]\S+|https?:\/\/\S+)(?=\s|$)/u.exec(line);
      if (citation) {
        fragment.append(mark("citation", citation[0]), line.slice(citation[0].length));
        return;
      }
      if (/^(?:取得 \d+ 条资料|本批新增 \d+ 条，累计取得 \d+ 条(?:，检索共匹配 \d+ 条)?|PubMed 文献检索 · 共 \d+ 条匹配，本次显示 \d+ 条)$/u.test(line)) {
        fragment.append(mark(state === "no_results" ? "notice" : "count", line));
        return;
      }
    }
    if (state === "failed" && line) fragment.append(mark("error", line));
    else if (state === "no_results" && line) fragment.append(mark("notice", line));
    else if (source === "skill" && line.startsWith("已加载 ")) fragment.append(mark("skill", line));
    else fragment.append(line);
  }

  function render(node, text, source, state) {
    // Output can contain paper titles, shell text, or model text with markup.
    // Classify known fields using text nodes and keep the original newlines.
    if (node.dataset.renderState === state && node.dataset.renderSource === source && node.textContent === text) return;
    node.dataset.renderState = state;
    node.dataset.renderSource = source;
    const fragment = document.createDocumentFragment();
    text.split("\n").forEach((line, index) => {
      if (index) fragment.append("\n");
      appendLine(fragment, line, source, state);
    });
    node.replaceChildren(fragment);
  }

  window.KagentExecutionOutput = {sourceOf, stateOf, render};
})();
