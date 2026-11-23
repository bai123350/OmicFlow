"use strict";

// The Rust conversation store owns completed turns. This view keeps only the
// current draft and a provisional bubble while a request is in flight.
(() => {
  const dock = document.querySelector("#chat-dock");
  const log = dock.querySelector("#chat-log");
  const empty = dock.querySelector("#chat-empty");
  const toggle = dock.querySelector("#chat-toggle");
  const form = dock.querySelector("#chat-form");
  const question = dock.querySelector("#chat-question");
  const send = dock.querySelector("#chat-send");
  const status = dock.querySelector("#chat-status");
  const error = dock.querySelector("#chat-error");
  const reload = dock.querySelector("#chat-reload");
  const clear = dock.querySelector("#chat-clear");
  const confirm = dock.querySelector("#chat-confirm");
  const cancelClear = dock.querySelector("#chat-cancel-clear");
  const doClear = dock.querySelector("#chat-do-clear");
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  let loading = false;
  let sending = false;
  let clearing = false;
  let composing = false;

  function element(tag, className, content) {
    const node = document.createElement(tag);
    node.className = className;
    node.textContent = content;
    return node;
  }

  function expand(open) {
    log.hidden = !open;
    toggle.setAttribute("aria-expanded", String(open));
    toggle.textContent = open ? "收起对话" : "展开对话";
    if (open) log.scrollTop = log.scrollHeight;
  }

  function controls() {
    const busy = loading || sending || clearing;
    send.disabled = busy || !question.value.trim();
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
    row.append(element("span", "speaker", "你"), element("p", "chat-body chat-user", user));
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
    row.append(element("span", "speaker agent", "Agent"), element("p", "chat-body", turn.answer));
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
      log.replaceChildren(empty, ...turns.map(renderTurn));
      empty.hidden = turns.length > 0;
      clear.hidden = turns.length === 0;
      reload.hidden = true;
      showError();
      if (!log.hidden) log.scrollTop = log.scrollHeight;
    } catch (reason) {
      showError(`读取对话失败 · ${reason}`);
      clear.hidden = reload.hidden = false;
    } finally {
      loading = false;
      controls();
    }
  }

  toggle.onclick = () => expand(log.hidden);
  reload.onclick = loadHistory;
  clear.onclick = () => { confirm.hidden = false; cancelClear.focus(); };
  cancelClear.onclick = () => { confirm.hidden = true; clear.focus(); };
  doClear.onclick = async () => {
    if (clearing || loading || sending || confirm.hidden) return;
    clearing = true;
    controls();
    try {
      await invoke("chat_clear");
      log.replaceChildren(empty);
      empty.hidden = false;
      confirm.hidden = clear.hidden = reload.hidden = true;
      showError();
      expand(false);
      question.focus();
    } catch (reason) {
      showError(`清空失败 · ${reason}`);
    } finally {
      clearing = false;
      controls();
    }
  };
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
    expand(true);
    try {
      const turn = await invoke("chat_send", {question: draft});
      pending.replaceWith(renderTurn(turn));
      clear.hidden = false;
      question.value = "";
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
})();
