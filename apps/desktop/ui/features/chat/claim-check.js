"use strict";

(() => {
  const mounts = new WeakMap();
  const pending = new Set();
  const unacknowledged = new Map();
  const tr = (zh, en) => window.KagentLocale.text(zh, en);
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  const verdicts = {supported:["支持", "Supported"], contradicted:["反证", "Contradicted"],
    mixed:["证据混合", "Mixed evidence"], unresolved:["证据不足", "Insufficient evidence"]};
  function el(tag, text, literal = false) {
    const item = document.createElement(tag);
    item.textContent = text;
    if (literal) item.translate = false;
    return item;
  }

  function active(view) {
    return view.box.isConnected && view.details.open && document.body.dataset.view === "workspace" &&
      history.state?.project?.path === view.target.project && window.KagentChat.sessionId === view.target.sessionId;
  }

  function sourceCard(source, notice, id) {
    const card = document.createElement("details");
    const anchored = source.level === "abstract" && typeof source.quote === "string" && source.quote.trim() &&
      typeof source.excerpt === "string" && source.excerpt.includes(source.quote);
    const supports = source.relation === "supports";
    const incomparable = source.relation === "incomparable" && typeof source.condition === "string" &&
      source.condition.trim() && source.excerpt?.includes(source.condition);
    const verified = anchored && (supports || incomparable || source.relation === "contradicts");
    const heading = el("summary", verified
      ? (incomparable ? tr("条件不可比", "Incomparable conditions") : supports ? tr("支持", "Supporting") : tr("反证", "Contrary"))
      : source.level === "bibliography" ? tr("仅有题录", "Bibliographic record only") : tr("摘要", "Abstract"));
    heading.append(` · [${id}] `, el("span", source.title, true));
    card.append(heading);
    card.open = Boolean(verified);
    if (verified) card.append(el("blockquote", source.quote, true));
    if (verified && source.condition && source.excerpt.includes(source.condition)) {
      const condition = el("p", tr("来源条件", "Source conditions") + " · ");
      condition.append(el("span", source.condition, true));
      card.append(condition);
    }
    if (!verified && source.excerpt && source.level === "abstract") card.append(el("blockquote", source.excerpt, true));
    const origin = [];
    if (source.previously_seen) origin.push(tr("原综述已收录", "Previously retrieved"));
    if (source.new_evidence) origin.push(tr("本次新增引文", "Newly verified passage"));
    if (source.query_indices?.length) origin.push(tr("检索", "Search") + " " + source.query_indices.join(", "));
    if (origin.length) card.append(el("small", origin.join(" · ")));
    const urls = new Set([source.url, source.doi_url].filter(value => typeof value === "string"));
    for (const url of urls) {
      let parsed;
      try { parsed = new URL(url); } catch { continue; }
      if (parsed.protocol !== "https:" || parsed.username || parsed.password) continue;
      const pmidUrl = source.pmid && `https://pubmed.ncbi.nlm.nih.gov/${source.pmid}/`;
      const line = url === pmidUrl ? `PMID ${source.pmid} · ${url}`
        : parsed.hostname === "doi.org" ? "DOI：" + url : "来源链接：" + url;
      const control = window.KagentChat.sourceControl(line, urls, true, notice);
      if (control) card.append(control);
    }
    return card;
  }

  function resultBody(result) {
    const fragment = document.createDocumentFragment();
    const queries = result.queries || [], sources = result.sources || [];
    if (result.summary) fragment.append(el("p", result.summary, true));
    const log = el("details", "");
    log.append(el("summary", tr(`实际检索 ${queries.length} 次 · 收录 ${sources.length} 条来源`,
      `${queries.length} searches attempted · ${sources.length} sources retained`)));
    const list = document.createElement("ol");
    for (const q of queries) {
      const row = el("li", q.purpose === "counterevidence" ? tr("查找反证", "Counterevidence") : tr("主题检索", "Topic search"));
      row.append(" · ", el("span", q.provider + " · " + q.query, true), " · ",
        el("span", tr(`返回 ${q.returned} 条`, `${q.returned} returned`)));
      if (q.error) row.append(" · ", el("span", q.error, true));
      list.append(row);
    }
    log.append(list);
    fragment.append(log);
    const gain = result.counterevidence_gain;
    if (Array.isArray(gain?.contradicts) && Array.isArray(gain.incomparable)) {
      const sourcesFor = ids => ids.map(id => `[${id}]`).join(" ");
      const opposing = gain.contradicts.length, differing = gain.incomparable.length;
      fragment.append(el("p", [
        tr("反证检索独有论文", "Papers found only by the counterevidence search"),
        tr(`相反结果 ${opposing} 篇`, `Contrary results: ${opposing}`) + " " + sourcesFor(gain.contradicts),
        tr(`条件不可比 ${differing} 篇`, `Incomparable conditions: ${differing}`) + " " + sourcesFor(gain.incomparable),
      ].map(s => s.trim()).join(" · ")));
    }
    const notice = el("p", "");
    notice.hidden = true;
    notice.setAttribute("role", "alert");
    sources.forEach((source, index) => fragment.append(sourceCard(source, notice, index + 1)));
    fragment.append(notice);
    return fragment;
  }

  function attempt(record, index) {
    const done = record.status === "completed" && record.result;
    const title = done ? tr(...(verdicts[record.result.verdict] ?? verdicts.unresolved))
      : record.status === "running" ? tr("补查中", "Checking") : tr("补查失败", "Check failed");
    const item = document.createElement(index ? "details" : "section");
    item.className = "claim-check-attempt";
    item.append(el(index ? "summary" : "strong", index ? title : tr("最近补查", "Latest check") + " · " + title));
    if (done) item.append(resultBody(record.result));
    if (record.error) item.append(el("p", record.error, true));
    return item;
  }

  function peers(view) {
    return [...document.querySelectorAll(".claim-check")].map(box => mounts.get(box))
      .filter(peer => peer && peer.key === view.key && active(peer));
  }
  function waiting(view) {
    view.button.disabled = true;
    view.status.replaceChildren(tr("正在补查所选结论", "Checking the selected conclusion") + " · ", el("span", view.target.claimText, true));
  }
  function present(view, records) {
    clearTimeout(view.timer);
    view.records = records;
    view.list.replaceChildren(...records.map(attempt));
    const running = records.some(record => record.status === "running");
    if (running || pending.has(view.key)) {
      waiting(view);
      if (running && !pending.has(view.key)) view.timer = setTimeout(() => read(view), 2500);
    } else {
      view.button.disabled = false;
      view.status.textContent = "";
      view.button.textContent = records[0]?.status === "failed" || unacknowledged.has(view.key)
        ? tr("重试补查", "Retry check") : records.length ? tr("再次补查此结论", "Check this conclusion again") : tr("补查此结论", "Check this conclusion");
    }
  }

  async function read(view) {
    if (!active(view)) return;
    view.key ??= JSON.stringify(view.target);
    const version = ++view.version;
    view.button.disabled = true;
    view.readFailed = false;
    try {
      const records = await invoke("claim_check_history", {target:view.target});
      if (!active(view) || version !== view.version) return;
      if (records.some(record => record.request_id === unacknowledged.get(view.key))) unacknowledged.delete(view.key);
      present(view, records);
    } catch (error) {
      if (!active(view) || version !== view.version) return;
      view.status.textContent = String(error);
      view.button.disabled = false;
      view.readFailed = true;
      view.button.textContent = tr("重试读取补查记录", "Retry loading checks");
    }
  }

  async function run(view) {
    if (!active(view) || view.button.disabled || pending.has(view.key)) return;
    if (view.readFailed) { await read(view); return; }
    const requestId = unacknowledged.get(view.key) || crypto.randomUUID();
    unacknowledged.set(view.key, requestId);
    pending.add(view.key);
    for (const peer of peers(view)) { ++peer.version; waiting(peer); }
    try {
      const record = await invoke("run_claim_check", {target:view.target, requestId});
      unacknowledged.delete(view.key);
      pending.delete(view.key);
      for (const peer of peers(view)) {
        ++peer.version;
        present(peer, [record, ...peer.records.filter(old => old.request_id !== record.request_id)]);
      }
    } catch (error) {
      pending.delete(view.key);
      for (const peer of peers(view)) {
        ++peer.version;
        present(peer, peer.records);
        peer.status.textContent = String(error);
      }
    }
  }

  function attach(details, turn, project, claimIndex, claimText) {
    const sessionId = window.KagentChat?.sessionId;
    if (!project || turn.mode === "replay") return;
    const target = {project, sessionId:sessionId ?? null, sourceRequestId:turn.request_id ?? null, claimIndex, claimText};
    if (!target.sourceRequestId) {
      if (!turn.user || !turn.answer) return;
      Object.assign(target, {question:turn.user, answer:turn.answer});
    }
    const box = document.createElement("section");
    box.className = "claim-check";
    box.hidden = !Number.isSafeInteger(sessionId);
    const button = el("button", tr("补查此结论", "Check this conclusion")), status = el("p", ""), list = el("div", "");
    button.type = "button";
    button.disabled = true;
    status.setAttribute("role", "status");
    const hint = el("p", tr("当前会话模型只根据所选结论和适用条件拟定检索词，在已启用的 PubMed 或 arXiv 中最多检索两次。",
      "The current chat model uses only this conclusion and its conditions to form search terms. Up to two searches run on enabled PubMed or arXiv sources."));
    hint.className = "claim-check-hint";
    box.append(button, hint, status, list);
    details.append(box);
    const view = {box, button, status, list, target, details, records:[], version:0};
    mounts.set(box, view);
    button.onclick = () => run(view);
    details.addEventListener("toggle", event => {
      if (event.target !== details) return;
      clearTimeout(view.timer);
      ++view.version;
      if (details.open && !box.hidden) void read(view);
    });
  }
  // On startup the transcript can arrive before the active session ID.
  // Bind such controls once. An already bound turn cannot follow a new session.
  document.addEventListener("kagent:chat-session-changed", event => {
    const sessionId = event.detail.sessionId;
    for (const box of document.querySelectorAll(".claim-check")) {
      const view = mounts.get(box);
      if (!view) continue;
      view.target.sessionId ??= sessionId;
      box.hidden = !Number.isSafeInteger(sessionId) || sessionId !== view.target.sessionId;
      if (box.hidden) {
        ++view.version;
        clearTimeout(view.timer);
        view.list.replaceChildren();
        view.status.textContent = "";
        view.records = [];
      } else if (view.details.open) {
        void read(view);
      }
    }
  });
  window.KagentClaimCheck = {attach};
})();
