"use strict";

(() => {
  const dialog = document.getElementById("literature-summary-dialog");
  const heading = document.getElementById("literature-summary-title");
  const body = document.getElementById("literature-summary-document");
  const location = document.getElementById("literature-summary-location");
  const cards = new WeakMap();

  dialog.addEventListener("close", () => { if (!dialog.open) body.replaceChildren(); });

  function attach(row, turn) {
    const tool = turn.research_tool;
    const localLiterature = tool?.source_providers?.some(row => row.providers?.includes("wisp-study"));
    if (turn.mode === "replay" || turn.agent_run?.stop_reason === "checkpoint" || !["literature_search", "research"].includes(turn.action) ||
        (!turn.source_urls?.length && !localLiterature) || tool?.pubmed_read) return;

    const panel = document.createElement("section");
    panel.className = "literature-summary-card";
    panel.hidden = true;
    const title = document.createElement("strong");
    title.textContent = "文献调研总结";
    const status = document.createElement("span");
    status.setAttribute("role", "status");
    const button = document.createElement("button");
    button.type = "button";
    button.className = "literature-summary-open";
    button.textContent = "打开总结文档";
    button.hidden = true;
    const retry = document.createElement("button");
    retry.type = "button";
    retry.textContent = "重试读取总结";
    retry.hidden = true;
    panel.append(title, status, button, retry);
    row.append(panel);

    const card = {panel, title, status, button, retry, turn, loading:false, scope:null};
    cards.set(row, card);
    button.onclick = () => {
      const report = card.report;
      if (!report || panel.hidden || !row.isConnected) return;
      heading.textContent = report.title;
      heading.translate = false;
      const markdown = report.markdown.replace(/^# [^\r\n]+\r?\n+/u, "");
      body.replaceChildren(window.KagentAnswerMarkup.render(markdown));
      const review = window.KagentClaimReview.render(turn, card.scope.projectPath, window.KagentAnswerView.sources(turn), body);
      if (review) body.append(review);
      body.scrollTop = 0;
      location.textContent = report.path ? `已保存到 ${report.path}` : report.file_error || "已保存在本机会话中。";
      if (report.evidence_path) location.append(document.createElement("br"), "离线证据包 · " + report.evidence_path);
      if (!dialog.open) dialog.showModal();
    };
  }

  function refresh(row, sessionId, projectPath, changed) {
    const card = cards.get(row);
    if (!card || (card.scope?.sessionId === sessionId && card.scope?.projectPath === projectPath)) return;
    const scope = {sessionId, projectPath};
    card.scope = scope;
    card.report = null;
    card.panel.hidden = true;
    card.button.hidden = card.retry.hidden = true;
    card.status.textContent = "";
    card.loading = false;
    if (sessionId === null) return;
    const turn = card.turn;
    const identity = turn.request_id ? {requestId:turn.request_id} : {question:turn.user, answer:turn.answer};
    card.retry.onclick = () => {
      card.scope = null;
      refresh(row, sessionId, projectPath, changed);
      changed();
    };
    card.loading = true;
    card.panel.hidden = false;
    card.status.textContent = "正在读取总结文档…";
    (async () => {
      try {
        const report = await window.__TAURI__.core.invoke("read_literature_summary", {...scope, ...identity});
        if (card.scope !== scope) return;
        card.report = report;
        card.panel.hidden = !report;
        if (!report) return;
        card.title.textContent = report.title;
        card.title.translate = false;
        card.button.hidden = false;
        card.status.textContent = report.file_error ? "项目副本未写入，可打开本机文档。" : "";
      } catch {
        if (card.scope !== scope) return;
        card.status.textContent = "暂时无法读取总结文档。";
        card.retry.hidden = false;
      } finally {
        if (card.scope === scope) {
          card.loading = false;
          changed();
        }
      }
    })();
  }

  window.KagentLiteratureSummary = {
    attach, refresh, loading:row => cards.get(row)?.loading,
    close:() => { if (dialog.open) dialog.close(); },
  };
})();
