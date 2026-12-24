"use strict";

(() => {
  const dialog = document.getElementById("literature-summary-dialog");
  const heading = document.getElementById("literature-summary-title");
  const body = document.getElementById("literature-summary-document");
  const location = document.getElementById("literature-summary-location");
  const cards = new WeakMap();
  const tr = (zh, en) => window.KagentLocale.text(zh, en);
  let archiveRequest;

  dialog.addEventListener("close", () => {
    if (!dialog.open) {
      archiveRequest = null;
      body.replaceChildren();
      location.replaceChildren();
    }
  });

  function sourceSections(archive) {
    // Parse the frozen offline document in an inert template. Only its recorded text enters the dialog.
    const template = document.createElement("template");
    template.innerHTML = archive.html;
    const contents = document.createDocumentFragment();
    for (const section of template.content.querySelectorAll("main > section")) {
      const title = section.querySelector(":scope > h2");
      const passage = section.querySelector(":scope > pre");
      if (!title || !passage) continue;
      const details = document.createElement("details");
      details.className = "literature-archive-source";
      const summary = document.createElement("summary");
      summary.textContent = title.textContent;
      const text = document.createElement("p");
      text.textContent = passage.textContent;
      details.append(summary, text);
      contents.append(details);
    }
    if (!contents.childElementCount) throw Error(tr("归档中没有可显示的证据记录。", "The archive has no readable evidence records."));
    return contents;
  }

  async function showArchive(card, trigger) {
    const request = {};
    archiveRequest = request;
    const {scope, report, turn} = card;
    const visible = () => dialog.open && archiveRequest === request && card.scope === scope;
    const scroll = body.scrollTop;
    const reportNodes = [...body.childNodes];
    const footer = [...location.childNodes];
    const back = document.createElement("button");
    back.type = "button";
    back.textContent = tr("返回总结", "Back to summary");
    back.onclick = () => {
      archiveRequest = null;
      heading.textContent = report.title;
      body.replaceChildren(...reportNodes);
      location.replaceChildren(...footer);
      body.scrollTop = scroll;
      trigger.focus({preventScroll:true});
    };
    heading.textContent = report.title + " · " + tr("归档证据", "Archived evidence");
    const status = document.createElement("p");
    status.setAttribute("role", "status");
    status.textContent = tr("正在读取归档证据…", "Loading archived evidence…");
    body.replaceChildren(status);
    body.scrollTop = 0;
    location.replaceChildren(back);
    back.focus();
    const identity = turn.request_id ? {requestId:turn.request_id} : {question:turn.user, answer:turn.answer};
    try {
      const archive = await window.__TAURI__.core.invoke("read_literature_evidence_archive", {...scope, ...identity, reportSha256:report.report_sha256});
      if (!visible()) return;
      if (!archive) {
        status.textContent = tr("未找到这份总结的归档证据。", "No archived evidence was found for this summary.");
        return;
      }
      const sections = sourceSections(archive);
      body.replaceChildren(sections);
      location.append(document.createElement("br"), tr("已核对证据包", "Verified evidence package") + " · SHA-256 " + archive.sha256);
      if (document.activeElement === back) body.querySelector("summary")?.focus({preventScroll:true});
    } catch (error) {
      if (visible()) status.textContent = tr("读取归档证据失败", "Could not read archived evidence") + " · " + String(error);
    }
  }

  function attach(row, turn) {
    if (turn.summary_out_of_scope) return;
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
      archiveRequest = null;
      heading.textContent = report.title;
      heading.translate = false;
      const markdown = report.markdown.replace(/^# [^\r\n]+\r?\n+/u, "");
      body.replaceChildren(window.KagentAnswerMarkup.render(markdown));
      const review = window.KagentClaimReview.render(turn, card.scope.projectPath, window.KagentAnswerView.sources(turn), body);
      if (review) body.append(review);
      body.scrollTop = 0;
      location.textContent = report.path ? `已保存到 ${report.path}` : report.file_error || "已保存在本机会话中。";
      if (report.evidence_path) location.append(document.createElement("br"), "离线证据包 · " + report.evidence_path);
      if (report.has_archived_evidence) {
        const open = document.createElement("button");
        open.type = "button";
        open.textContent = tr("查看归档证据", "View archived evidence");
        open.onclick = () => showArchive(card, open);
        location.append(document.createElement("br"), open);
      }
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
