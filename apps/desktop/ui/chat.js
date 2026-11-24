"use strict";

// The Rust conversation store owns completed turns. This view keeps only the
// current draft and a provisional bubble while a request is in flight.
(() => {
  const dock = document.querySelector("#chat-dock");
  const log = dock.querySelector("#chat-log");
  const empty = dock.querySelector("#chat-empty");
  const form = dock.querySelector("#chat-form");
  const question = dock.querySelector("#chat-question");
  const send = dock.querySelector("#chat-send");
  const templateToggle = dock.querySelector("#chat-templates-toggle");
  const templates = dock.querySelector("#chat-templates");
  const status = dock.querySelector("#chat-status");
  const error = dock.querySelector("#chat-error");
  const reload = dock.querySelector("#chat-reload");
  const clear = dock.querySelector("#chat-clear");
  const confirm = dock.querySelector("#chat-confirm");
  const cancelClear = dock.querySelector("#chat-cancel-clear");
  const doClear = dock.querySelector("#chat-do-clear");
  const jobsPane = dock.querySelector("#chat-jobs");
  const jobCount = dock.querySelector("#job-count");
  const jobList = dock.querySelector("#job-list");
  const jobError = dock.querySelector("#job-error");
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  let loading = false;
  let sending = false;
  let clearing = false;
  let composing = false;
  let draftRequest;
  let turnsByRequest = new Map();
  let receipts = [];
  let jobsTimer;
  let readingJobs = false;
  let refreshRequested = false;
  let cleared = 0;
  let historyFailed = false;

  function element(tag, className, content) {
    const node = document.createElement(tag);
    node.className = className;
    node.textContent = content;
    return node;
  }

  const states = {waiting:"等待前置步骤", blocked:"前置失败，未启动", queued:"已排队", starting:"正在启动", running:"运行中", unknown:"待核对", succeeded:"已完成", failed:"失败"};
  const finished = job => ["succeeded", "failed", "blocked"].includes(job.state);
  const evidenceReads = new WeakSet();
  const evidenceStates = {pending:"等待采集", tracking:"采集中", complete:"采集完成", unavailable:"暂时无法读取"};
  const findingKinds = {error:"错误文字", warning:"警告文字", diagnostic:"标准错误输出"};

  function evidencePanel(operation) {
    const panel = element("details", "job-evidence", "");
    panel.dataset.operationId = operation;
    panel.append(element("summary", "", "关键输出证据"), element("p", "evidence-status", ""), element("pre", "evidence-lines", ""));
    panel.addEventListener("toggle", () => readEvidence(panel));
    return panel;
  }

  async function readEvidence(panel) {
    if (!panel.open || panel.dataset.status === "complete" || evidenceReads.has(panel)) return;
    evidenceReads.add(panel);
    const [, status, excerpt] = panel.children;
    if (!status.textContent) text(status, "正在读取…");
    try {
      const page = await invoke("chat_job_evidence", {operation:panel.dataset.operationId});
      if (!panel.isConnected) return;
      panel.dataset.status = page.status;
      const discarded = page.dropped ? `中段省略 ${page.dropped} 条` : "";
      text(status, [evidenceStates[page.status] || page.status, discarded, page.detail].filter(Boolean).join(" · "));
      const lines = page.findings.map(f => `${f.stream} 字节 [${f.offset}, ${f.end}) · ${findingKinds[f.kind] || f.kind}\n${f.text}`);
      text(excerpt, lines.length ? lines.join("\n\n") : "尚无关键输出");
    } catch (reason) {
      text(status, `证据读取失败 · ${reason}`);
    } finally {
      evidenceReads.delete(panel);
    }
  }

  function renderReceipts() {
    const groups = new Map();
    for (const job of receipts) {
      const key = job.request_id || job.operation;
      if (!groups.has(key)) groups.set(key, []);
      groups.get(key).push(job);
    }
    const existing = new Map(Array.from(jobList.children, node => [node.dataset.request, node]));
    let index = 0;
    for (const [key, jobs] of groups) {
      let group = existing.get(key);
      if (!group) {
        group = element("section", "receipt-group", "");
        group.dataset.request = key;
        group.append(element("h4", "receipt-question", ""));
      }
      existing.delete(key);
      const label = turnsByRequest.get(key) || `需求 ${key}`;
      if (group.firstChild.textContent !== label) group.firstChild.textContent = label;
      group.firstChild.title = label;
      const cards = new Map(Array.from(group.querySelectorAll(".receipt-card"), node => [node.dataset.operation, node]));
      for (const job of jobs) {
        let card = cards.get(job.operation);
        if (!card) {
          card = element("article", "receipt-card", "");
          card.dataset.operation = job.operation;
          card.append(element("b", "receipt-host", ""), element("span", "receipt-state", ""),
            element("p", "receipt-location", ""), element("p", "receipt-detail", ""),
            element("span", "receipt-warning", "有标准错误输出"), element("pre", "receipt-output", ""), element("small", "receipt-id", ""),
            evidencePanel(job.operation));
          group.append(card);
        }
        cards.delete(job.operation);
        card.dataset.state = job.state;
        const [host, state, location, detail, warning, output, id, evidence] = card.children;
        const count = job.finding_count || 0;
        text(evidence.firstChild, count ? `关键输出证据 · ${count} 条` : "关键输出证据");
        const stateLabel = states[job.state] || job.state;
        text(host, job.host);
        text(state, job.exit_code == null ? stateLabel : `${stateLabel} · 退出码 ${job.exit_code}`);
        const step = job.step_count > 1 ? `第 ${job.step_index}/${job.step_count} 步 · ` : "";
        text(location, `${step}${job.kind} · ${job.workdir}`);
        const explanation = [job.reason, job.detail].filter(Boolean).join(" · ");
        text(detail, explanation);
        detail.hidden = !explanation;
        const excerpt = job.output || "";
        warning.hidden = !excerpt.startsWith("[stderr] ");
        const follow = output.textContent !== excerpt &&
          output.scrollTop + output.clientHeight >= output.scrollHeight - 2;
        output.hidden = !excerpt;
        if (output.textContent !== excerpt) {
          output.textContent = excerpt;
          if (follow) output.scrollTop = output.scrollHeight;
        }
        text(id, `作业 ${job.operation}`);
      }
      for (const node of cards.values()) node.remove();
      if (jobList.children[index] !== group) jobList.insertBefore(group, jobList.children[index] || null);
      index++;
    }
    for (const node of existing.values()) node.remove();
    text(jobCount, String(receipts.length));
    jobsPane.hidden = !receipts.length && jobError.hidden;
    clear.hidden = !historyFailed && !log.querySelector(".chat-turn") && !receipts.some(finished);
  }

  async function refreshJobs() {
    clearTimeout(jobsTimer);
    if (readingJobs) {
      refreshRequested = true;
      return;
    }
    readingJobs = true;
    refreshRequested = false;
    const generation = cleared;
    try {
      const next = await invoke("chat_jobs");
      if (generation === cleared) receipts = next;
      jobError.hidden = true;
    } catch (reason) {
      jobError.textContent = `回执更新失败 · ${reason}`;
      jobError.hidden = false;
    } finally {
      readingJobs = false;
      renderReceipts();
      jobList.querySelectorAll(".job-evidence[open]").forEach(readEvidence);
      jobsTimer = setTimeout(refreshJobs, refreshRequested ? 0 : 2000);
    }
  }

  function controls() {
    const busy = loading || sending || clearing;
    send.disabled = busy || !question.value.trim();
    templateToggle.disabled = busy;
    if (busy) setTemplatesOpen(false);
    reload.disabled = clear.disabled = doClear.disabled = cancelClear.disabled = busy;
    question.readOnly = sending;
    status.textContent = sending ? "正在处理…" : loading ? "正在读取记录…" : clearing ? "正在清空…" : "";
  }

  function showError(message = "") {
    error.textContent = message;
    error.hidden = !message;
  }

  function turnNode(user) {
    const row = element("article", "chat-turn", "");
    row.append(element("span", "user-label", "你"), element("p", "chat-body chat-user", user));
    return row;
  }

  function evidenceText(item) {
    const stamp = Number.isFinite(item.last_success_ms)
      ? new Date(item.last_success_ms).toLocaleString("zh-CN", {hour12: false})
      : "暂无成功样本";
    const health = {
      ok: "采样正常", pending: "待采样", degraded: "采样异常", unreachable: "采集通道不可达",
    }[item.status] ?? item.status;
    return [item.host, stamp, health, item.stale ? "样本陈旧" : ""].filter(Boolean).join(" · ");
  }

  function renderTurn(turn) {
    const row = turnNode(turn.user);
    row.append(element("span", "speaker agent", "Kagent"), element("p", "chat-body", turn.answer));
    const meta = element("div", "turn-meta", turn.mode === "local" ? "本地回复" : "模型回复");
    if (turn.evidence?.length) {
      const sources = element("details", "turn-sources", "");
      const items = document.createElement("ul");
      for (const item of turn.evidence) items.append(element("li", "", evidenceText(item)));
      sources.append(element("summary", "", `采样依据 · ${items.childElementCount} 条`), items);
      meta.append(sources);
    }
    row.append(meta);
    return row;
  }

  async function loadHistory() {
    if (sending || loading || clearing) return;
    loading = true;
    confirm.hidden = true;
    controls();
    try {
      const turns = await invoke("chat_history");
      turnsByRequest = new Map(turns.map(turn => [turn.request_id, turn.user]));
      historyFailed = false;
      log.replaceChildren(empty, ...turns.map(renderTurn));
      empty.hidden = turns.length > 0;
      renderReceipts();
      reload.hidden = true;
      showError();
      log.scrollTop = log.scrollHeight;
    } catch (reason) {
      historyFailed = true;
      showError(`读取对话失败 · ${reason}`);
      clear.hidden = reload.hidden = false;
    } finally {
      loading = false;
      controls();
    }
  }

  reload.onclick = loadHistory;
  clear.onclick = () => { confirm.hidden = false; cancelClear.focus(); };
  cancelClear.onclick = () => { confirm.hidden = true; clear.focus(); };
  doClear.onclick = async () => {
    if (clearing || loading || sending || confirm.hidden) return;
    clearing = true;
    controls();
    try {
      await invoke("chat_clear");
      cleared++;
      draftRequest = undefined;
      historyFailed = false;
      const activePlans = new Set(receipts.filter(job => !finished(job)).map(job => job.request_id || job.operation));
      receipts = receipts.filter(job => activePlans.has(job.request_id || job.operation));
      turnsByRequest.clear();
      log.replaceChildren(empty);
      empty.hidden = false;
      confirm.hidden = clear.hidden = reload.hidden = true;
      showError();
      renderReceipts();
      refreshJobs();
      question.focus();
    } catch (reason) {
      showError(`清空失败 · ${reason}`);
    } finally {
      clearing = false;
      controls();
    }
  };
  function setTemplatesOpen(open) {
    templates.hidden = !open;
    templateToggle.setAttribute("aria-expanded", String(open));
  }

  templateToggle.addEventListener("click", () => setTemplatesOpen(templates.hidden));
  templates.addEventListener("click", event => {
    const choice = event.target.closest("button[data-draft]");
    if (!choice || templateToggle.disabled) return;
    question.setRangeText(choice.dataset.draft, question.selectionStart, question.selectionEnd, "end");
    setTemplatesOpen(false);
    question.focus();
    question.dispatchEvent(new Event("input", {bubbles: true}));
  });
  const templateTools = templateToggle.parentElement;
  templateTools.addEventListener("keydown", event => {
    if (event.key === "Escape" && !templates.hidden) {
      event.preventDefault();
      setTemplatesOpen(false);
      templateToggle.focus();
    }
  });
  templateTools.addEventListener("focusout", event => {
    if (!templateTools.contains(event.relatedTarget)) setTemplatesOpen(false);
  });
  document.addEventListener("pointerdown", event => {
    if (!templates.hidden && !templateTools.contains(event.target)) setTemplatesOpen(false);
  });

  question.addEventListener("input", controls);
  question.addEventListener("compositionstart", () => { composing = true; });
  question.addEventListener("compositionend", () => { composing = false; });
  question.addEventListener("keydown", event => {
    if (event.key !== "Enter" || event.shiftKey || event.isComposing || composing || event.keyCode === 229) return;
    event.preventDefault();
    if (!send.disabled && !event.repeat) form.requestSubmit();
  });
  form.onsubmit = async event => {
    event.preventDefault();
    const draft = question.value.trim();
    if (composing || !draft || sending || loading || clearing) return;
    sending = true;
    confirm.hidden = true;
    controls();
    showError();
    empty.hidden = true;
    const pending = turnNode(draft);
    log.append(pending);
    log.scrollTop = log.scrollHeight;
    try {
      if (draftRequest?.question !== draft) draftRequest = {question: draft, requestId: crypto.randomUUID()};
      const turn = await invoke("chat_send", draftRequest);
      turnsByRequest.set(turn.request_id || draftRequest.requestId, turn.user);
      draftRequest = undefined;
      pending.replaceWith(renderTurn(turn));
      clear.hidden = false;
      question.value = "";
      refreshJobs();
      log.scrollTop = log.scrollHeight;
    } catch (reason) {
      pending.remove();
      empty.hidden = log.childElementCount > 1;
      reload.hidden = false;
      showError(`发送失败 · ${reason}`);
    } finally {
      sending = false;
      controls();
    }
    if (!question.value) loadHistory();
  };
  loadHistory();
  refreshJobs();
})();
