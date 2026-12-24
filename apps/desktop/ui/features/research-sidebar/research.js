"use strict";

(() => {
  const pane = document.getElementById("research-pane");
  const locale = window.KagentLocale;
  const tr = (zh, en) => locale.text(zh, en);
  const invoke = (command, args) => window.KagentNavigation.invoke(command, args);
  const tools = () => window.KagentWorkspaceTools;
  const fileView = () => window.KagentFiles;
  const idleStates = new Set(["succeeded", "failed", "blocked", "cancelled", "needs_evidence",
    "needs_clarification", "model_error", "no_progress", "budget_exhausted"]);
  const labels = {
    pending:["待执行", "Pending"], queued:["已排队", "Queued"], waiting:["等待", "Waiting"], starting:["正在启动", "Starting"],
    running:["运行中", "Running"], succeeded:["已完成", "Completed"], failed:["失败", "Failed"],
    needs_evidence:["待补证", "Evidence missing"], ready:["等待决策", "Awaiting decision"],
    thinking:["正在决策", "Deciding"], waiting_evidence:["等待步骤证据", "Awaiting step evidence"],
    needs_clarification:["待用户澄清", "Awaiting clarification"], model_error:["模型决策中断", "Model decision interrupted"],
    no_progress:["无进展停机", "Stopped for lack of progress"], budget_exhausted:["已达轮数上限", "Round limit reached"],
    blocked:["受阻", "Blocked"], unknown:["待核对", "Needs verification"], paused:["已暂停", "Paused"],
    cancelling:["正在取消", "Cancelling"], cancelled:["已取消", "Cancelled"], stopped:["已停止", "Stopped"],
    no_results:["未找到匹配资料", "No matching sources"], interrupted:["状态待确认", "Status unconfirmed"],
    unconfirmed:["等待回执", "Awaiting receipt"],
    literature:["文献调研", "Literature research"], metrics:["实验指标", "Experiment metrics"],
    join:["汇总研究证据", "Synthesize evidence"], report:["研究报告", "Research report"],
  };
  const replayStates = {"待派发":"queued", "已登记":"queued", "已排队":"queued", "正在启动":"starting",
    "运行中":"running", "成功":"succeeded", "已完成":"succeeded", "失败":"failed", "受阻":"blocked", "待核对":"unknown",
    "已取消":"cancelled", "等待前置步骤":"waiting", "受前置失败阻止":"blocked"};
  let scope = {projectPath:null, sessionId:null};
  let active = false;
  let turns = [];
  let overview = null;
  let selectedTask = null;
  let detail = null;
  let live = null;
  let citation = null;
  let preview = null;
  let taskError = "";
  let overviewError = "";
  let fetching = false;
  let artifactsPending = false;
  let wasVisible = false;
  let refreshTimer;
  let detailRequest = 0;
  let focusTask = false;
  let focusOperation = null;
  let anonymousTurn = 0;
  let registeredHosts = new Set();
  const anonymousTurnIds = new WeakMap();

  function element(tag, className, content = "") {
    const item = document.createElement(tag);
    if (className) item.className = className;
    item.textContent = content;
    return item;
  }

  function literal(tag, className, content) {
    const item = element(tag, className, content);
    item.translate = false;
    return item;
  }

  function button(zh, en, action, key) {
    const item = element("button", "research-action", tr(zh, en));
    item.type = "button";
    if (key) item.dataset.researchFocus = key;
    item.addEventListener("click", action);
    return item;
  }

  const records = element("div", "research-records");
  pane.append(records);

  function section(name) {
    const item = element("details", "research-section");
    item.id = `research-${name}`;
    const heading = element("summary", "research-section-title");
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("class", "research-section-icon");
    svg.setAttribute("aria-hidden", "true");
    const use = document.createElementNS(svg.namespaceURI, "use");
    use.setAttribute("href", `features/research-sidebar/icons.svg#${name}`);
    svg.append(use);
    const label = element("span");
    const note = element("span", "research-section-note");
    heading.append(svg, label, note);
    const content = element("div", "research-section-content");
    item.append(heading, content);
    records.append(item);
    return {item, heading, label, note, content};
  }

  const progress = section("progress");
  const evidence = section("evidence");
  const artifacts = section("artifacts");
  const previewBox = element("section", "research-preview");
  previewBox.id = "research-preview";
  previewBox.hidden = true;
  records.after(previewBox);

  function summarize(section, label, note, hasContent) {
    section.label.textContent = label;
    section.note.textContent = note;
    if (section.hasContent !== hasContent) {
      section.hasContent = hasContent;
      section.item.open = hasContent;
    }
  }

  function countLabel(count) {
    return tr(`${count} 项`, `${count} ${count === 1 ? "item" : "items"}`);
  }

  function emptyLabel(zh, en) {
    if (overviewError) return tr("读取失败", "Unavailable");
    if (isScoped() && !overview) return tr("正在读取…", "Loading…");
    return tr(zh, en);
  }

  function status(state) {
    if (Object.hasOwn(labels, state)) return tr(...labels[state]);
    return locale.text(state || "");
  }

  function message(zh, en) {
    return element("p", "research-muted", tr(zh, en));
  }

  function showError(text) {
    const error = literal("p", "research-error", text);
    error.setAttribute("role", "status");
    return error;
  }

  function paint(section, value, render) {
    const snapshot = JSON.stringify([locale.language, value]);
    if (section.snapshot === snapshot) return;
    section.snapshot = snapshot;
    const active = document.activeElement;
    const inside = section.content.contains(active);
    section.content.replaceChildren(...render());
    if (!inside) return;
    const key = active.dataset.researchFocus;
    const replacement = key && Array.from(section.content.querySelectorAll("[data-research-focus]"))
      .find(item => item.dataset.researchFocus === key);
    (replacement || section.heading).focus({preventScroll:true});
  }

  const requests = () => overview?.tasks || [];
  const outputs = () => overview?.artifacts || [];
  const isVisible = () => active && !pane.hidden;
  const isScoped = () => Number.isInteger(scope.sessionId);
  const selected = () => requests().find(item => item.id === selectedTask);
  const chosenLive = () => live && live.id === selectedTask ? live : null;
  const current = () => selected() || (chosenLive() && {id:live.id, title:live.title, state:"running", kind:"live"});
  const registered = host => registeredHosts.has(host);

  function turnId(turn) {
    if (turn.request_id) return `request:${turn.request_id}`;
    if (!anonymousTurnIds.has(turn)) anonymousTurnIds.set(turn, `legacy:${++anonymousTurn}`);
    return anonymousTurnIds.get(turn);
  }

  function syncRegisteredHosts() {
    const hosts = (window.KagentFleet?.nodes() || []).filter(node => !node.local).map(node => node.host);
    if (hosts.length === registeredHosts.size && hosts.every(host => registeredHosts.has(host))) return;
    registeredHosts = new Set(hosts);
    if (isVisible()) render();
  }

  function actionRow(...actions) {
    const row = element("div", "research-actions");
    row.append(...actions.filter(Boolean));
    return row;
  }

  function detailControl(task, zh = "查看任务", en = "View task") {
    if (!task || task.kind === "live") return null;
    return button(zh, en, () => window.OmicFlowTasks.open(task.id, task.kind === "plan"), `task-detail:${task.id}`);
  }

  function stepItem(step) {
    const state = replayStates[step.state] || step.state;
    const row = element("li", "research-step");
    row.dataset.state = state;
    if (step.operation) {
      row.dataset.operationId = step.operation;
      row.tabIndex = -1;
    }
    const heading = element("div", "research-step-head");
    const ordinal = step.ordinal ?? step.step;
    const title = step.label || (step.kind && status(step.kind)) || tr(`第 ${ordinal} 步`, `Step ${ordinal}`);
    heading.append(literal("span", "research-title", title), element("span", "research-state", status(state)));
    row.append(heading);
    const location = [step.host, step.workdir].filter(Boolean).join(" · ");
    if (location) row.append(literal("p", "research-meta", location));
    const reason = step.reason || (state === "failed" && (step.detail || step.output || step.result ||
      (step.exit_code != null && tr(`退出码 ${step.exit_code}`, `Exit code ${step.exit_code}`))));
    if (reason) row.append(literal("p", "research-reason", reason));
    if (["failed", "blocked"].includes(state) && registered(step.host)) {
      const open = button("打开终端", "Open terminal", () => {
        if (registered(step.host)) window.KagentFleet.showTerminal(step.host);
      }, `terminal:${step.operation || ordinal}:${step.host}`);
      open.title = step.host;
      row.append(actionRow(open));
    }
    return row;
  }

  function renderProgress() {
    const tasks = [...requests()];
    if (live && !tasks.some(item => item.id === live.id)) tasks.unshift({id:live.id, title:live.title, kind:"live", state:"running"});
    summarize(progress, tr("任务进度", "Task progress"), tasks.length ? countLabel(tasks.length) : emptyLabel("暂无任务", "No tasks"),
      tasks.length > 0 || Boolean(overviewError));
    const task = current();
    const decision = detail?.control?.state === "active" && detail.decision?.model?.provider !== "local" && detail.decision;
    const pending = decision?.status === "needs_clarification";
    const modelError = decision?.status === "model_error";
    const issue = detail?.issue || detail?.phase_note;
    const activity = chosenLive();
    const steps = activity?.steps?.length ? activity.steps : detail?.steps || [];
    paint(progress, [tasks, selectedTask, overviewError, taskError, Boolean(overview), isScoped(), pending, modelError,
      detail?.decision?.question, issue, activity?.message, steps, overview?.truncated,
      steps.filter(step => step.host).map(step => registered(step.host))], () => {
      const nodes = [];
      if (overviewError) nodes.push(showError(overviewError), actionRow(button("重试", "Retry", () => refresh(true), "retry")));
      if (!tasks.length) {
        if (!overviewError) nodes.push(overview || !isScoped() ? message("当前对话暂无研究任务。", "No research tasks in this chat.")
          : message("正在读取研究任务…", "Loading research tasks…"));
        return nodes;
      }
      const chooser = element("select", "research-task-select");
      chooser.id = "research-task-select";
      chooser.setAttribute("aria-label", tr("研究任务", "Research task"));
      chooser.dataset.researchFocus = "task-select";
      for (const item of tasks) {
        const option = new Option(item.title || item.id, item.id);
        option.translate = false;
        chooser.add(option);
      }
      chooser.value = selectedTask;
      chooser.addEventListener("change", () => selectTask(chooser.value));
      nodes.push(chooser);
      if (task) {
        const measured = Number.isSafeInteger(task.total) && task.total > 0 && Number.isSafeInteger(task.finished) && task.finished >= 0;
        const state = element("div", "research-task-state", [status(task.state), measured &&
          tr(`${task.finished} / ${task.total} 步`, `${task.finished} / ${task.total} steps`)].filter(Boolean).join(" · "));
        state.dataset.state = task.state;
        if (measured) {
          const bar = element("progress", "research-progress-bar");
          bar.max = task.total;
          bar.value = task.finished;
          bar.setAttribute("aria-label", tr("已完成步骤", "Completed steps"));
          state.append(bar);
        }
        nodes.push(state);
      }
      if (taskError) nodes.push(showError(taskError));
      if (pending) {
        const question = detail.decision.question?.question;
        const notice = message("待操作 · 等待你的回答", "Action needed · Awaiting your answer");
        notice.classList.add("research-pending");
        nodes.push(notice);
        if (question) nodes.push(literal("p", "research-reason", question));
      } else if (modelError) {
        const notice = message("待操作 · 模型调用中断", "Action needed · Model call interrupted");
        notice.classList.add("research-pending");
        nodes.push(notice);
      }
      if (issue || activity?.message) nodes.push(literal("p", "research-reason", issue || activity.message));
      if (steps.length) {
        const list = element("ol", "research-steps");
        list.append(...steps.map(stepItem));
        nodes.push(list);
      }
      nodes.push(actionRow(detailControl(task, pending ? "回答研究问题" : "查看任务",
        pending ? "Answer research question" : "View task"), button("刷新", "Refresh", () => refresh(true), "refresh")));
      if (overview?.truncated) nodes.push(message("仅展示最近记录。", "Showing recent records."));
      return nodes;
    });
    if (!isVisible()) return;
    const chooser = document.getElementById("research-task-select");
    if (focusOperation && focusOperation.task !== selectedTask) focusOperation = null;
    if (focusOperation && (detail || taskError)) {
      const target = Array.from(progress.content.querySelectorAll("[data-operation-id]"))
        .find(row => row.dataset.operationId === focusOperation.id);
      focusOperation = null;
      if (target && (focusTask || document.activeElement === chooser)) {
        focusTask = false;
        target.focus({preventScroll:true});
        target.scrollIntoView({block:"nearest"});
      }
    }
    if (focusTask && task) {
      focusTask = false;
      chooser?.focus({preventScroll:true});
    }
  }

  function citationRows() {
    const rows = [];
    for (const turn of turns) {
      if (!inProject(turn)) continue;
      const view = window.KagentAnswerView;
      const bibliography = view.sources(turn);
      if (!bibliography) continue;
      const cited = view.citedSources(turn);
      for (const record of bibliography.records) {
        if (cited.has(record.number)) rows.push({turn, record, key:[turnId(turn), record.number]});
      }
    }
    if (!selectedTask || !rows.some(row => row.turn.request_id === selectedTask) || citation) return rows;
    return rows.filter(row => row.turn.request_id === selectedTask);
  }

  function inProject(turn) {
    const tool = turn.research_tool;
    if (tool?.source_evidence && tool.source_evidence.project !== scope.projectPath) return false;
    const bibliography = tool?.pubmed_bibliography;
    if (bibliography && Object.hasOwn(bibliography, "project")) return bibliography.project === scope.projectPath;
    return typeof tool?.continuation_project !== "string" || tool.continuation_project === scope.projectPath;
  }

  const matchesCitation = (row, selection = citation) => Boolean(selection && row.key[0] === selection.key[0] && row.key[1] === selection.key[1]);

  const sourceLevels = {
    bibliography:["题录", "Bibliographic record"], abstract:["摘要", "Abstract"],
    fulltext_excerpt:["全文节选", "Full-text excerpt"],
  };

  function storedSource(row) {
    const entries = row.turn.research_tool?.source_evidence?.sources;
    if (!Array.isArray(entries)) return null;
    const matches = entries.filter(entry => entry?.id === row.record.number);
    if (matches.length !== 1) return null;
    const source = matches[0];
    if (!Object.hasOwn(sourceLevels, source.level)) return null;
    return source;
  }

  function sourceRecord(row) {
    const source = row.source;
    const feedback = element("p", "research-source-status research-meta");
    feedback.setAttribute("role", "status");
    const noExcerpt = tr("暂无已保存的原文片段。", "No source excerpt was saved.");
    if (!source) {
      feedback.textContent = noExcerpt;
      return feedback;
    }
    const panel = element("div", "research-source-record");
    const meta = element("div", "research-source-meta");
    const level = tr(...sourceLevels[source.level]);
    meta.append(element("span", "research-source-level",
      level + (source.truncated === true ? tr("（已截短）", " (truncated)") : "")));
    const page = Number.isSafeInteger(source.page) && source.page > 0 ? source.page : null;
    const pageLabel = page == null ? "" : tr(`第 ${page} 页`, `Page ${page}`);
    if (pageLabel) meta.append(element("span", "research-source-page research-meta", pageLabel));
    panel.append(meta);
    const excerpt = source.level !== "bibliography" && typeof source.text === "string" && source.text.trim();
    if (excerpt) panel.append(literal("blockquote", "research-source-excerpt", source.text));
    else feedback.textContent = noExcerpt;
    if (pageLabel) {
      const {projectPath, sessionId} = scope;
      const requestId = row.turn.request_id;
      const sourceId = source.id;
      const key = JSON.stringify(row.key);
      const copy = button("复制页码", "Copy page reference", async () => {
        try {
          await navigator.clipboard.writeText(row.record.title + " · " + pageLabel);
          feedback.textContent = tr("已复制页码。", "Page reference copied.");
        } catch {
          feedback.textContent = tr("无法复制页码。", "Could not copy the page reference.");
        }
      }, `copy-source-page:${key}`);
      const location = source.wisp_study;
      const canOpen = location?.page === page && typeof location.library_id === "string" && location.library_id.startsWith("L-") &&
        typeof location.paper_id === "string" && location.paper_id.length > 0 && Boolean(projectPath && requestId) && Number.isSafeInteger(sessionId);
      const open = canOpen && button("在 WispStudy 打开原文", "Open source in WispStudy", async event => {
        const control = event.currentTarget;
        control.disabled = true;
        feedback.textContent = "";
        try {
          await invoke("open_wisp_study_source", {projectPath, sessionId, requestId, sourceId});
          feedback.textContent = tr("已请求打开 WispStudy。", "Requested to open WispStudy.");
        } catch {
          feedback.textContent = tr("无法打开 WispStudy，可复制页码。", "Could not open WispStudy. You can copy the page reference.");
        } finally {
          control.disabled = false;
        }
      }, `open-wisp-source:${key}`);
      panel.append(actionRow(open, copy));
    }
    panel.append(feedback);
    return panel;
  }

  function paper(row) {
    const item = element("details", "research-citation");
    const key = `citation:${JSON.stringify(row.key)}`;
    const summary = literal("summary", "research-title", `[${row.record.number}] ${row.record.title}`);
    item.dataset.citationNumber = String(row.record.number);
    summary.dataset.researchFocus = key;
    item.append(summary);
    if (matchesCitation(row)) {
      item.open = true;
      item.dataset.selected = "";
    }
    const body = element("div", "research-citation-body");
    const notice = element("p", "doi-notice");
    notice.hidden = true;
    notice.setAttribute("role", "alert");
    if (row.turn.user) body.append(literal("p", "research-meta", row.turn.user));
    for (const line of row.record.details) {
      const link = window.KagentAnswerView.sourceControl?.(row.turn, line, notice);
      body.append(link || literal("p", "research-meta", line));
    }
    body.append(sourceRecord(row), notice);
    if (item.open && citation.returnFocus) body.append(actionRow(button("返回引用处", "Back to citation", returnToCitation, "back-to-citation")));
    item.append(body);
    return item;
  }

  function returnToCitation() {
    const target = citation?.returnFocus;
    if (!target) return;
    if (typeof target === "function") target();
    else if (target.isConnected) {
      if (tools().compact) tools().close({restoreFocus:false});
      target.focus();
    }
  }

  function renderEvidence() {
    const rows = citationRows().map(row => ({...row, source:storedSource(row)}));
    const metrics = outputs().filter(output => output.kind === "metrics" && (!selectedTask || output.task_id === selectedTask));
    const task = selected();
    const sources = task?.evidence_count > 0 ? task.evidence_count : 0;
    const visibleCount = rows.length + metrics.length;
    const evidenceNote = sources ? tr("含任务取证", "Task evidence")
      : visibleCount ? countLabel(visibleCount) : emptyLabel("暂无记录", "No records");
    summarize(evidence, tr("证据", "Evidence"), evidenceNote, visibleCount > 0 || sources > 0);
    const selectedKey = citation?.key;
    paint(evidence, [rows.map(row => [row.key, row.record, row.turn.user, row.source]), metrics, sources, selectedTask, selectedKey,
      Boolean(citation?.returnFocus), evidenceNote, metrics.map(output => output.host && registered(output.host))], () => {
      const nodes = rows.map(paper);
      nodes.push(...metrics.map(artifactRow));
      if (sources && task) nodes.push(actionRow(detailControl(task, "查看任务取证", "View task evidence")));
      if (!nodes.length) nodes.push(element("p", "research-muted",
        emptyLabel("当前对话暂无已引用文献或实验指标。", "No cited papers or experiment metrics in this chat.")));
      return nodes;
    });
  }

  function basename(path) { return path.split(/[\\/]/u).at(-1); }

  function parent(path, host) {
    const separators = host ? "/" : "\\/";
    const boundary = Math.max(...Array.from(separators, character => path.lastIndexOf(character)));
    if (boundary < 0) return "";
    if (boundary === 0 || (!host && /^[a-z]:$/iu.test(path.slice(0, boundary)))) return path.slice(0, boundary + 1);
    return path.slice(0, boundary);
  }

  function artifactReply(output) {
    if (!output.request_id || !["report", "literature"].includes(output.kind)) return null;
    const matches = turns.filter(turn => turn.request_id === output.request_id && turn.mode !== "replay" &&
      (output.kind === "report" ? turn.action === "job_report" :
        ["research", "literature_search"].includes(turn.action) && inProject(turn)));
    return matches.length === 1 ? matches[0] : null;
  }

  function artifactRow(output) {
    const context = scope;
    const item = element("article", "research-artifact");
    const host = output.host || "";
    const path = output.available && output.path;
    const directory = path && parent(path, host);
    const metrics = output.kind === "metrics";
    const remote = Boolean(host);
    const verified = !remote && path && /^[a-f0-9]{64}$/iu.test(output.verified_sha256 ?? "");
    item.dataset.artifactKind = output.kind;
    item.dataset.artifactIntegrity = remote ? "recorded-remote" : verified ? "verified-local" : "unverified-local";
    if (metrics && output.operation) item.dataset.artifactOperation = output.operation;
    const title = literal("h4", "research-title", output.title || (path && basename(path)) || status(output.kind));
    if (path) title.title = path;
    item.append(title);
    const integrity = element("p", "research-meta research-integrity", remote
      ? tr("作业回执已记录 · 当前服务器文件未校验", "Run receipt recorded · Current server file not verified")
      : verified ? tr("本机副本已校验", "Verified local copy")
        : tr("暂无已校验的本机副本", "No verified local copy"));
    if (verified) integrity.title = `SHA-256 ${output.verified_sha256}`;
    item.append(integrity);
    if (path) item.append(literal("p", "research-meta", [host, path].filter(Boolean).join(" · ")));
    if (metrics && output.operation) {
      const operation = literal("p", "research-meta", tr(`操作 ${output.operation.slice(0, 12)}`, `Operation ${output.operation.slice(0, 12)}`));
      operation.title = output.operation;
      item.append(operation);
    }
    const reply = artifactReply(output);
    if (output.kind === "literature" && !reply) item.append(message(
      output.request_id ? "原始答复当前无法定位。" : "未登记原始答复。",
      output.request_id ? "Original reply is outside the current transcript." : "No original reply recorded."));
    if (output.kind === "report" && !output.task_id && !reply) item.append(message(
      "当前会话没有可定位的报告来源。", "No report source is available in this chat."));
    const storedSummary = output.kind === "literature" && output.request_id;
    const canOpen = (path || storedSummary) && (!host || registered(host));
    const actions = actionRow(
      output.kind === "report" && output.task_id && button("查看任务来源", "View source task",
        () => { if (scope === context) window.OmicFlowTasks.open(output.task_id, true, {scopeToSession:true}); }, `artifact-task:${output.id}`),
      reply && button(output.kind === "report" ? "定位报告答复" : "定位原始答复",
        output.kind === "report" ? "Locate report reply" : "Locate original reply",
        () => { if (scope === context) window.KagentChat.focusTurn(reply.request_id, context); }, `artifact-reply:${output.id}`),
      metrics && output.task_id && output.operation && button("查看指标操作", "View metrics operation",
        () => { if (scope === context) showTask(output.task_id, output.operation); }, `artifact-operation:${output.id}`),
      canOpen && button("预览", "Preview", event => showPreview(output, event.currentTarget), `preview:${output.id}`),
      canOpen && directory && button("打开目录", "Open folder", () => fileView()?.openDirectory(directory, host), `folder:${output.id}`),
      canOpen && path && button("在文件中打开", "Open in Files", () => fileView()?.openFile(path, host), `file:${output.id}`),
    );
    if (actions.childElementCount) item.append(actions);
    return item;
  }

  function renderArtifacts() {
    const tasks = new Set(requests().map(task => task.id));
    const rows = outputs().filter(output => !tasks.has(output.task_id) || !selectedTask || selectedTask === output.task_id);
    const note = rows.length ? countLabel(rows.length) : emptyLabel("暂无产物", "No artifacts");
    summarize(artifacts, tr("产物", "Artifacts"), note, rows.length > 0);
    paint(artifacts, [rows, note, rows.map(output => [output.host && registered(output.host), Boolean(artifactReply(output))])], () => rows.length
      ? rows.map(artifactRow) : [element("p", "research-muted", emptyLabel("当前对话暂无已登记产物。", "No recorded artifacts in this chat."))]);
  }

  function closePreview(restore = false) {
    const focus = preview?.back;
    preview = null;
    previewBox.hidden = true;
    previewBox.replaceChildren();
    if (restore) {
      if (focus?.isConnected) focus.focus({preventScroll:true});
      else artifacts.heading.focus({preventScroll:true});
    }
  }

  function renderPreview() {
    if (!preview) return;
    const {output, data, error} = preview;
    const title = literal("h4", "research-title", output.title);
    title.id = "research-preview-title";
    const header = element("header", "research-preview-head");
    header.append(title, button("关闭预览", "Close preview", () => closePreview(true), "close-preview"));
    const content = element("div", "research-preview-body");
    content.tabIndex = 0;
    if (error) content.append(showError(error));
    else if (!data) content.append(message("正在读取预览…", "Loading preview…"));
    else if (data.markdown != null) content.append(window.KagentAnswerMarkup.render(data.markdown));
    else if (data.kind === "text") {
      if (data.content) content.append(literal("pre", "", data.content));
      else content.append(message("此文件为空。", "This file is empty."));
      if (data.truncated) content.append(message("仅显示文件开头。", "Showing the beginning of the file."));
    } else if (data.kind === "image" && /^data:image\/(?:png|jpeg|gif|webp);base64,[A-Za-z0-9+/]+=*$/u.test(data.content)) {
      const image = document.createElement("img");
      image.alt = output.title;
      image.src = data.content;
      content.append(image);
    } else content.append(message("此文件暂无预览。", "Preview is unavailable for this file."));
    const closeFocused = previewBox.contains(document.activeElement);
    previewBox.setAttribute("aria-labelledby", title.id);
    previewBox.replaceChildren(header, content);
    previewBox.hidden = false;
    if (closeFocused) header.lastElementChild.focus({preventScroll:true});
  }

  async function showPreview(output, back) {
    const request = {output, back};
    preview = request;
    renderPreview();
    previewBox.querySelector("button").focus();
    try {
      let data;
      if (output.available && output.path) {
        if (output.host && !await window.KagentFleet.prepareFileHost(output.host)) {
          throw Error(tr("暂时无法连接此服务器。", "This server is unavailable."));
        }
        if (preview !== request) return;
        data = await invoke("workspace_preview_file", {path:output.path, host:output.host || null, projectPath:scope.projectPath});
      } else {
        data = await invoke("read_literature_summary", {...scope, requestId:output.request_id});
      }
      if (preview !== request) return;
      request.data = data;
      if (!data) request.error = tr("文件暂不可用。", "File unavailable.");
    } catch (error) {
      if (preview !== request) return;
      request.error = String(error);
    }
    renderPreview();
  }

  function render() {
    renderProgress();
    renderEvidence();
    renderArtifacts();
  }

  function selectTask(id) {
    if (selectedTask === id) return;
    selectedTask = id;
    detail = null;
    taskError = "";
    citation = null;
    closePreview();
    render();
    void loadDetails();
  }

  async function loadDetails() {
    const version = ++detailRequest;
    const task = selected();
    const context = scope;
    if (!task || !isVisible()) return;
    const valid = () => context === scope && version === detailRequest && selectedTask === task.id;
    try {
      const isPlan = task.kind === "plan";
      const data = isPlan ? await invoke("research_plan", {taskId:task.id}) : await invoke("task_replay", {taskId:task.id, page:1});
      if (!valid() || data.task_id !== task.id || (isPlan && data.project !== scope.projectPath)) return;
      detail = isPlan ? data : {...data, steps:data.latest_operations};
      taskError = "";
    } catch (error) {
      if (!valid()) return;
      taskError = `${tr("读取任务失败", "Could not load task")} · ${error}`;
    }
    render();
  }

  function ensureSelected() {
    const tasks = requests();
    if (live?.id === selectedTask || tasks.some(task => task.id === selectedTask)) return;
    selectedTask = live?.id || tasks[0]?.id || null;
    detail = null;
    taskError = "";
  }

  async function refresh(includeArtifacts = false) {
    clearTimeout(refreshTimer);
    if (!isVisible() || !isScoped()) return;
    if (fetching) {
      artifactsPending ||= includeArtifacts;
      return;
    }
    const context = scope;
    includeArtifacts ||= !overview;
    const prior = new Map(requests().map(task => [task.id, task]));
    fetching = true;
    try {
      const data = await invoke("workspace_research_overview", {...context, includeArtifacts});
      if (scope !== context) return;
      overview = {...data, artifacts:includeArtifacts ? data.artifacts : outputs()};
      if (!includeArtifacts) {
        artifactsPending ||= data.tasks.some(task => {
          const previous = prior.get(task.id);
          return task.finished > (previous?.finished ?? 0) ||
            (idleStates.has(task.state) && task.state !== previous?.state);
        });
      }
      overviewError = "";
      ensureSelected();
      render();
      await loadDetails();
    } catch (error) {
      if (scope !== context) return;
      overviewError = `${tr("读取研究记录失败", "Could not load research records")} · ${error}`;
      render();
    } finally {
      if (scope === context) {
        fetching = false;
        if (isVisible() && artifactsPending) {
          artifactsPending = false;
          void refresh(true);
        } else if (isVisible() && !overviewError && requests().some(task => !idleStates.has(task.state))) {
          refreshTimer = setTimeout(() => refresh(false), 4000);
        }
      }
    }
  }

  function update({projectPath = null, sessionId = null, turns:entries = [], active:inWorkspace = sessionId != null} = {}) {
    active = inWorkspace;
    if (scope.projectPath !== projectPath || scope.sessionId !== sessionId) {
      clearTimeout(refreshTimer);
      scope = {projectPath, sessionId};
      overview = detail = live = citation = selectedTask = null;
      focusOperation = null;
      overviewError = taskError = "";
      fetching = focusTask = artifactsPending = false;
      ++detailRequest;
      closePreview();
    }
    turns = entries;
    if (citation && !turns.some(turn => turnId(turn) === citation.key[0])) citation = null;
    render();
    void refresh(true);
  }

  function showCitation(turn, number, {returnFocus} = {}) {
    const selection = {key:[turnId(turn), number], returnFocus};
    if (!inProject(turn) || !turns.some(item => turnId(item) === selection.key[0]) ||
        !window.KagentAnswerView.citedSources(turn).has(number)) return false;
    const record = window.KagentAnswerView.sources(turn)?.records.filter(item => item.number === number);
    if (record?.length !== 1) return false;
    citation = selection;
    evidence.item.open = true;
    renderEvidence();
    tools().open("research");
    if (!isVisible()) return false;
    const target = evidence.content.querySelector("[data-selected] > summary");
    if (target) target.parentElement.open = true;
    target?.focus({preventScroll:true});
    target?.scrollIntoView({block:"nearest"});
    return Boolean(target);
  }

  function showTask(id, operation = null) {
    if (!id) return false;
    progress.item.open = true;
    focusTask = true;
    focusOperation = operation ? {task:id, id:operation} : null;
    selectTask(id);
    tools().open("research", {focus:!operation});
    renderProgress();
    return isVisible();
  }

  document.addEventListener("kagent:tools-updated", () => {
    const visible = isVisible();
    if (visible && !wasVisible) void refresh(true);
    if (!visible) {
      clearTimeout(refreshTimer);
      focusOperation = null;
    }
    wasVisible = visible;
  });
  document.addEventListener("kagent:task-receipt", () => { if (isVisible()) void refresh(false); });
  document.addEventListener("kagent:research-overview-invalidated", () => { if (isVisible()) void refresh(true); });
  document.addEventListener("kagent:fleet-updated", syncRegisteredHosts);
  document.addEventListener("kagent:research-live", event => {
    const next = event.detail;
    if (next && (next.projectPath !== scope.projectPath || next.sessionId !== scope.sessionId)) return;
    live = next;
    ensureSelected();
    render();
    if (!next) void refresh(true);
  });
  window.addEventListener("kagent:localechange", () => { render(); renderPreview(); });
  pane.addEventListener("keydown", event => {
    if (event.key !== "Escape" || !previewBox.contains(event.target)) return;
    event.preventDefault();
    closePreview(true);
  });
  window.KagentResearchSidebar = {update, showCitation, showTask};
  syncRegisteredHosts();
  render();
})();
