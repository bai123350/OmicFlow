"use strict";

// The Rust conversation store owns completed turns. This view keeps only the
// current draft and a provisional bubble while a request is in flight.
(() => {
  const dock = document.querySelector("#chat-dock");
  const log = dock.querySelector("#chat-log");
  const empty = dock.querySelector("#chat-empty");
  const welcomeActions = empty.querySelector(".chat-welcome-actions");
  const welcomeMaterials = empty.querySelector("#chat-welcome-materials");
  const form = dock.querySelector("#chat-form");
  const question = dock.querySelector("#chat-question");
  const literatureHint = dock.querySelector("#literature-hint");
  const reviewBudget = dock.querySelector("#review-budget");
  const reviewLimit = dock.querySelector("#review-max-iterations");
  const reviewDefault = dock.querySelector("#review-default");
  const reviewBudgetError = dock.querySelector("#review-budget-error");
  const runView = window.KagentRun;
  const researchSidebar = window.KagentResearchSidebar;
  const literaturePrefix = /^\s*(?:(?:请帮我|帮我|请)\s*)?(?:在本机\s*)?(检索文献|调研文献)\s*[:：]\s*/u;
  const planPrefix = /^\s*(?:(?:请帮我|帮我|请)\s*)?(?:跨节点研究|科研计划)\s*[:：]/u;
  const exportPrefix = /^\s*导出研究报告(?:$|[\s:：])/u;
  const send = dock.querySelector("#chat-send");
  const templateToggle = dock.querySelector("#chat-templates-toggle");
  const templates = dock.querySelector("#chat-templates");
  const projectFile = dock.querySelector("#chat-add-project-file");
  const projectDirectory = dock.querySelector("#chat-add-project-directory");
  const addPages = new Map(Array.from(templates.querySelectorAll("[data-add-page]"), page => [page.dataset.addPage, page]));
  const addPageOpeners = new Map(Array.from(templates.querySelectorAll("[data-add-view]"), button => [button.dataset.addView, button]));
  const modelToggle = dock.querySelector("#chat-model-toggle");
  const modelPicker = dock.querySelector("#chat-model-picker");
  const modelSearch = dock.querySelector("#chat-model-search");
  const modelList = dock.querySelector("#chat-model-options");
  const modelRefresh = dock.querySelector("#chat-model-refresh");
  const modelError = dock.querySelector("#chat-model-error");
  const modelStatus = dock.querySelector("#chat-model-status");
  const modelNotices = dock.querySelector("#chat-model-notices");
  const status = dock.querySelector("#chat-status");
  const error = dock.querySelector("#chat-error");
  const reload = dock.querySelector("#chat-reload");
  const clear = dock.querySelector("#chat-clear");
  const confirm = dock.querySelector("#chat-confirm");
  const cancelClear = dock.querySelector("#chat-cancel-clear");
  const doClear = dock.querySelector("#chat-do-clear");
  const jobsPane = dock.querySelector("#chat-jobs");
  const jobsToggle = dock.querySelector("#chat-jobs-toggle");
  const jobCount = dock.querySelector("#job-count");
  const jobList = dock.querySelector("#job-list");
  const jobError = dock.querySelector("#job-error");
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  const composerFiles = window.KagentComposerFiles;
  let historyRequest = null;
  let sending = false;
  let clearing = false;
  let switching = false;
  let activeSession = null;
  let pendingSession = null;
  let sessionLoadFailed = false;
  let multipleSessions = false;
  const drafts = new Map();
  let composing = false;
  let draftRequest;
  let attachment;
  let attachmentProject;
  let fileReferences = [];
  let trackedDraft = question.value;
  let submittedDraft;
  const interruptedDrafts = new Map();
  let lastDraftContext;
  let failedAttempt;
  const renderedTurns = new WeakMap();
  let continuation = null;
  const receiptId = /^[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}$/iu;
  let turnsByRequest = new Map();
  let receipts = [];
  let jobsTimer;
  let readingJobs = false;
  let refreshRequested = false;
  let cleared = 0;
  let historyFailed = false;
  let selectedModel = null;
  let loadingInitialModel = true;
  let modelOptions = [];
  let savingModel = false;
  let refreshingModels = false;
  let discoveredModels = false;
  let nextCatalog = 0;
  let selectionVersion = 0;
  let addPage = "actions";

  function updateFileReferences() {
    const previous = trackedDraft;
    const current = question.value;
    trackedDraft = current;
    if (previous === current || !fileReferences.length) return;
    let start = 0;
    while (start < previous.length && start < current.length && previous[start] === current[start]) start++;
    let previousEnd = previous.length;
    let currentEnd = current.length;
    while (previousEnd > start && currentEnd > start && previous[previousEnd - 1] === current[currentEnd - 1]) {
      previousEnd--;
      currentEnd--;
    }
    // Keep the registered ranges that survived the edit, shifting any that came after it.
    fileReferences = fileReferences.flatMap(reference => {
      let position = reference.start;
      if (position + reference.marker.length > start) {
        if (position < previousEnd) return [];
        position += currentEnd - previousEnd;
      }
      const end = position + reference.marker.length;
      if ((end < current.length && current[end] !== "\n") || current.slice(position, end) !== reference.marker) return [];
      return [{...reference, start:position}];
    });
  }

  function recordDraftFile({host, path, start, marker}) {
    if (!Number.isInteger(start) || start < 0 || !marker || !path ||
        question.value.slice(start, start + marker.length) !== marker) return;
    updateFileReferences();
    const projectPath = history.state?.project?.path ?? null;
    fileReferences = [...fileReferences, {host, path, start, marker, projectPath}];
  }

  function captureDraft() {
    updateFileReferences();
    return {
      text:question.value,
      selection:[question.selectionStart, question.selectionEnd, question.selectionDirection],
      limit:reviewLimit.value,
      request:draftRequest,
      attachment,
      project:attachmentProject,
      files:fileReferences,
    };
  }

  function restoreDraft(saved) {
    question.value = saved?.text ?? "";
    trackedDraft = question.value;
    fileReferences = saved?.files ?? [];
    reviewLimit.value = saved?.limit ?? "";
    draftRequest = saved?.request;
    attachmentProject = historyProject();
    attachment = saved?.project === attachmentProject ? saved.attachment : undefined;
    if (saved?.selection) question.setSelectionRange(...saved.selection);
  }

  const draftScopeKey = (projectPath, sessionId) => JSON.stringify([projectPath, sessionId]);
  function resumeInterruptedDraft() {
    if (document.body.dataset.view !== "workspace" || question.value) return;
    const key = draftScopeKey(historyProject(), activeSession);
    const saved = interruptedDrafts.get(key);
    if (!saved) return;
    interruptedDrafts.delete(key);
    restoreDraft(saved);
  }

  function draftContext() {
    updateFileReferences();
    if (document.body.dataset.view !== "workspace") {
      return {projectPath:null, sessionId:null, model:null, assistant:null, files:[]};
    }
    const projectPath = history.state?.project?.path ?? null;
    const assistant = attachment && attachmentProject === projectPath
      ? {kind:attachment.kind, title:attachment.title} : null;
    let model = null;
    if (!loadingInitialModel && !switching && !savingModel && assistant?.kind !== "acp") {
      const selection = selectedModel ?? {provider:"local", model:null};
      const option = modelOptions.find(item => sameModel(item, selectedModel));
      model = {provider:selection.provider, model:selection.model ?? null, label:option?.label || selection.model || "本地模式"};
    }
    const files = [];
    const seen = new Set();
    const references = fileReferences.filter(reference => reference.projectPath === projectPath);
    for (const {host, path} of [...references, ...composerFiles.entries({projectPath, sessionId:activeSession})]) {
      const key = JSON.stringify([host, path]);
      if (seen.has(key)) continue;
      seen.add(key);
      files.push({host, path});
    }
    return {projectPath, sessionId:activeSession, model, assistant, files};
  }

  function publishDraftContext() {
    const detail = draftContext();
    composerFiles.sync({projectPath:detail.projectPath, sessionId:detail.sessionId}, templateToggle.disabled);
    const signature = JSON.stringify(detail);
    if (signature === lastDraftContext) return;
    lastDraftContext = signature;
    document.dispatchEvent(new CustomEvent("kagent:chat-context-updated", {detail}));
  }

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

  function setJobsOpen(open) {
    const following = log.scrollTop + log.clientHeight >= log.scrollHeight - 3;
    jobsPane.toggleAttribute("data-open", open);
    jobsToggle.setAttribute("aria-expanded", String(open));
    if (following) log.scrollTop = log.scrollHeight;
  }

  jobsToggle.addEventListener("click", () => {
    const open = !jobsPane.hasAttribute("data-open");
    setJobsOpen(open);
    if (open) jobsPane.focus({preventScroll:true});
  });
  jobsPane.addEventListener("focusin", () => {
    if (!jobsPane.hasAttribute("data-open")) setJobsOpen(true);
  });
  function dismissJobs(event) {
    if (event.key !== "Escape" || !jobsPane.hasAttribute("data-open") || !jobsToggle.offsetWidth) return;
    event.preventDefault();
    setJobsOpen(false);
    jobsToggle.focus({preventScroll:true});
  }
  jobsToggle.addEventListener("keydown", dismissJobs);
  jobsPane.addEventListener("keydown", dismissJobs);

  function renderReceipts() {
    const hadFocus = jobsToggle === document.activeElement || jobsPane.contains(document.activeElement);
    const groups = new Map();
    for (const job of receipts) {
      const key = job.parent_plan_id || job.request_id || job.operation;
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
        const header = element("div", "receipt-header", "");
        header.append(element("h4", "receipt-question", ""));
        if (jobs[0].request_id && !/[\s\p{Cc}]/u.test(key)) {
          const result = element("button", "receipt-result", "查结果");
          result.type = "button";
          result.dataset.draft = `任务结果：${key}`;
          result.title = `在对话框填入任务 ${key} 的结果查询`;
          result.setAttribute("aria-label", result.title);
          result.disabled = templateToggle.disabled;
          const replay = element("button", "receipt-replay", "回放");
          replay.type = "button";
          replay.setAttribute("aria-label", `查看任务 ${key} 的执行记录`);
          replay.addEventListener("click", () => window.OmicFlowTasks.open(key, Boolean(jobs[0].parent_plan_id)));
          header.append(replay, result);
        }
        group.append(header);
      }
      existing.delete(key);
      const label = turnsByRequest.get(key) || `需求 ${key}`;
      const heading = group.querySelector(".receipt-question");
      text(heading, label);
      heading.title = label;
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
        const step = job.parent_ordinal ? `第 ${job.parent_ordinal} 步 · ` : job.step_count > 1 ? `第 ${job.step_index}/${job.step_count} 步 · ` : "";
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
    const hasError = !jobError.hidden;
    const noJobs = !receipts.length && !hasError;
    jobsPane.hidden = jobsToggle.hidden = noJobs;
    jobsToggle.toggleAttribute("data-error", hasError);
    text(jobsToggle, hasError ? "任务回执 · 更新失败" : `任务回执（${receipts.length}）`);
    if (noJobs) {
      if (jobsPane.hasAttribute("data-open")) setJobsOpen(false);
      if (hadFocus) question.focus({preventScroll:true});
    }
    clear.hidden = !historyFailed && !log.querySelector(".chat-turn") && (multipleSessions || !receipts.some(finished));
  }

  async function refreshJobs() {
    clearTimeout(jobsTimer);
    if (document.hidden || document.body.dataset.view !== "workspace") return;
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
      if (!document.hidden && document.body.dataset.view === "workspace") {
        const delay = receipts.some(job => !finished(job)) || !jobError.hidden ? 2000 : 15000;
        jobsTimer = setTimeout(refreshJobs, refreshRequested ? 0 : delay);
      }
    }
  }

  function chatBusy() {
    return historyRequest !== null || sending || clearing || switching || pendingSession !== null;
  }

  function sessionUnavailable() {
    return activeSession === null || sessionLoadFailed;
  }

  function controls() {
    const busy = chatBusy();
    const prompt = submittedDraft?.text ?? question.value;
    const context = {projectPath:historyProject(), sessionId:activeSession};
    const notebook = composerFiles.notebook(context);
    const prefix = !attachment && literaturePrefix.exec(prompt);
    const searching = Boolean(prefix);
    const review = prefix?.[1] === "调研文献";
    const plan = !attachment && planPrefix.test(prompt);
    const exporting = !attachment && exportPrefix.test(prompt);
    const usesModel = selectedModel && selectedModel.provider !== "local";
    const workflow = attachment?.kind === "workflow";
    const external = attachment?.kind === "acp";
    const needsModel = (attachment || notebook) && !external && !usesModel;
    if (!review && !plan && !workflow) reviewLimit.value = "";
    reviewBudget.hidden = !(review || plan || workflow) || !usesModel;
    const attachmentChip = document.getElementById("chat-assistant-chip");
    attachmentChip.hidden = !attachment;
    attachmentChip.disabled = busy;
    if (attachment) {
      const type = external ? "外部 Agent" : workflow ? "工作流" : "专家";
      attachmentChip.textContent = type + " · " + attachment.title + "　×";
      attachmentChip.setAttribute("aria-label", "移除" + type + attachment.title);
    }
    reviewLimit.disabled = busy || reviewBudget.hidden;
    reviewLimit.setAttribute("aria-invalid", String(!reviewLimit.validity.valid));
    reviewBudgetError.hidden = reviewLimit.validity.valid;
    if (!reviewBudgetError.hidden) {
      reviewBudgetError.textContent = reviewLimit.validity.rangeOverflow
        ? `轮数最大支持 ${reviewLimit.max}。` : "请输入正整数。";
    }
    const incomplete = searching && !prompt.slice(prefix[0].length).trim();
    const fileCommand = (searching || exporting) && (!!notebook || composerFiles.entries(context).length > 0);
    const noteLimit = external || workflow ? 16384 : 8192;
    const oversized = notebook && new TextEncoder().encode(composerFiles.message(
      prompt.trim(), context, fileReferences.filter(ref => ref.projectPath === context.projectPath)
    )).length > noteLimit;
    literatureHint.hidden = !searching && !plan && !exporting && !needsModel && !external && !notebook;
    if (fileCommand) {
      literatureHint.textContent = window.KagentLocale.text(
        "此命令需要单独发送，请先移除草稿中的文件引用或笔记摘录。", "Send this command by itself. Remove file references and notebook excerpts first.");
    } else if (oversized) {
      literatureHint.textContent = window.KagentLocale.text("问题和附件合计超出限制，请缩短问题或减少勾选的单元。", "Shorten the question or select fewer cells.") + " (" + noteLimit / 1024 + " KiB)";
    } else if (external && !notebook) {
      literatureHint.textContent = "发送给所选外部 Agent，并附上此 Agent 在当前项目和会话中的最近对话摘录。";
    } else if (needsModel) {
      literatureHint.textContent = window.KagentLocale.text("请先选择对话模型。", "Choose a chat model first.");
    } else if (notebook) {
      literatureHint.textContent = window.KagentLocale.text("笔记摘录将发送给 ", "Notebook excerpt goes to ") +
        (attachment?.title || window.KagentLocale.text("研究方法审读", "Methods reviewer"));
    } else if (exporting) {
      literatureHint.textContent = "默认导出本会话在当前项目创建的最近一项科研计划。指定计划时，在命令后加空格和任务编号。";
    } else {
      literatureHint.textContent = plan ? (usesModel ? "所选模型将收到科研目标及证据摘要。用「数据库：PubMed、Crossref、OpenAlex」指定检索库，省略时使用 Crossref。" : "可用「数据库：PubMed、Crossref、OpenAlex」指定本机检索库。省略时使用 Crossref，服务器读取各自目录的指标。") : review ? (usesModel ? "检索关键词会发送至 Crossref，模型将根据返回的书目决定下一步。" :
        "本地模式读取一页 Crossref 书目，选择模型后可进行多轮调研。") : "将检索关键词和筛选条件发送至 Crossref。";
    }
    question.setAttribute("aria-describedby", literatureHint.hidden ? "composer-hint" : "composer-hint literature-hint");
    send.disabled = busy || sessionUnavailable() || needsModel || (!external && (loadingInitialModel || savingModel)) ||
      !question.value.trim() || incomplete || fileCommand || oversized || !reviewLimit.validity.valid;
    templateToggle.disabled = busy;
    projectFile.disabled = projectDirectory.disabled = busy || !history.state?.project?.path;
    jobList.querySelectorAll(".receipt-result").forEach(button => { button.disabled = busy; });
    log.querySelectorAll(".pubmed-retry").forEach(button => { button.disabled = busy || historyFailed; });
    log.querySelectorAll(".source-read-abstract").forEach(button => {
      button.hidden = (button.dataset.project ?? null) !== (history.state?.project?.path ?? null);
      button.disabled = button.hidden || busy || historyFailed || savingModel || loadingInitialModel;
    });
    if (continuation) {
      const button = continuation.button;
      button.hidden = !usesModel || continuation.project !== (history.state?.project?.path ?? null) ||
        window.KagentLiteratureSummary.loading(continuation.row);
      button.disabled = button.hidden || busy || historyFailed || savingModel || loadingInitialModel;
    }
    welcomeActions.disabled = busy;
    welcomeMaterials.disabled = projectFile.disabled;
    modelToggle.disabled = busy;
    if (busy) {
      setTemplatesOpen(false);
      setModelPickerOpen(false);
    }
    reload.disabled = cancelClear.disabled = busy;
    clear.disabled = doClear.disabled = busy || sessionUnavailable();
    const readOnly = sending || switching;
    if (question.readOnly !== readOnly) {
      question.readOnly = readOnly;
      question.dispatchEvent(new Event("kagent:draft-lock-changed"));
    }
    status.textContent = sending ? (review ? "正在调研文献…" : searching ? "正在检索 Crossref…" : "正在处理…") : historyRequest ? "正在读取记录…" : clearing ? "正在清空…" : "";
    publishDraftContext();
  }
  let budgetRequest = 0;
  async function refreshDefault(projectPath) {
    const request = ++budgetRequest;
    reviewDefault.textContent = "";
    reviewLimit.placeholder = "默认轮数";
    try {
      const settings = projectPath
        ? await invoke("get_project_agent_settings", {projectPath})
        : await invoke("get_agent_settings");
      if (request !== budgetRequest) return;
      reviewDefault.textContent = `${settings.project_override ? "项目" : "应用"}默认 ${settings.max_iterations} 轮`;
      reviewLimit.placeholder = String(settings.max_iterations);
    } catch {
      if (request === budgetRequest) reviewDefault.textContent = "默认轮数读取失败";
    }
  }
  document.addEventListener("kagent:project-opened", event => refreshDefault(event.detail?.path));
  document.addEventListener("kagent:workspace-left", () => { budgetRequest++; });
  document.addEventListener("kagent:agent-settings-changed", event => {
    const projectPath = history.state?.project?.path;
    if (document.body.dataset.view === "workspace" && (!event.detail.projectPath || event.detail.projectPath === projectPath)) {
      refreshDefault(projectPath);
    }
  });
  reviewLimit.addEventListener("input", controls);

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

  function sourceDoi(line) {
    const source = /^DOI：https:\/\/doi\.org\/([^\s?#\\]+)$/u.exec(line);
    if (!source) return null;
    try {
      const doi = decodeURIComponent(source[1]);
      if (/^10\.\d{4,9}(?:\.\d+)*\/[^\s\\\u0000-\u001f\u007f-\u009f]+$/u.test(doi) &&
          !doi.split("/").some(part => part === "." || part === "..")) return doi;
    } catch {
      // Malformed escapes in stored text do not become clickable.
    }
    return null;
  }

  function sourceControl(line, verifiedUrls, pubmed, notice, replayLinks) {
    const doi = (!verifiedUrls || verifiedUrls.has(line.slice("DOI：".length))) && sourceDoi(line);
    const pmidMatch = (pubmed || verifiedUrls) && /^PMID ([1-9]\d{0,8}) · (https:\/\/pubmed\.ncbi\.nlm\.nih\.gov\/\1\/)$/u.exec(line);
    const pmid = pmidMatch && (!verifiedUrls || verifiedUrls.has(pmidMatch[2])) && pmidMatch[1];
    const link = line.startsWith("来源链接：") && line.slice("来源链接：".length);
    const source = link && verifiedUrls?.has(link) ? link : null;
    if (!doi && !pmid && !source) return null;
    // Copy only addresses that passed the same checks as the visible buttons.
    const address = source || (pmid ? pmidMatch[2] : line.slice("DOI：".length));
    replayLinks?.add(address);
    const button = element("button", "doi-source", replayLinks ? address : pmid || doi || "打开来源");
    button.type = "button";
    button.title = source ? "使用所选浏览器打开科研来源" : pmid ? "使用所选浏览器打开 PubMed" : "使用所选浏览器打开 DOI";
    button.setAttribute("aria-label", button.title + " " + (replayLinks ? address : pmid || doi || source));
    button.onclick = async () => {
      if (button.getAttribute("aria-busy") === "true") return;
      button.setAttribute("aria-busy", "true");
      notice.hidden = true;
      try {
        if (source) await invoke("open_research_source", {url:source});
        else if (pmid) await invoke("open_pubmed_record", {pmid});
        else await invoke("open_literature_doi", {doi});
      } catch (reason) {
        notice.textContent = (source ? "打开科研来源失败 · " : pmid ? "打开 PubMed 失败 · " : "打开 DOI 失败 · ") + reason;
        notice.hidden = false;
      } finally {
        button.removeAttribute("aria-busy");
      }
    };
    const control = element("span", "answer-source-link", source ? "来源链接：" : pmid ? "PMID " : "DOI：");
    control.append(button);
    return control;
  }

  // Task replay can supply line-specific navigation. Keep its original line indices.
  function literatureAnswer(answer, verifiedUrls, decorateLine, pubmed = false) {
    const body = element("div", "chat-body", "");
    const notice = element("p", "doi-notice", "");
    notice.setAttribute("role", "alert");
    notice.hidden = true;
    for (const [index, line] of answer.split("\n").entries()) {
      if (index) body.append("\n");
      body.append(sourceControl(line, verifiedUrls, pubmed, notice) || decorateLine?.(line, index) ||
        (/^(?:\d+\.|\[\d+\]) /u.test(line) ? element("strong", "citation-title", line) : line));
    }
    body.append(notice);
    return body;
  }

  function pubmedRetryQuery(turn) {
    if (turn.action !== "research" || turn.mode === "replay" || turn.source_urls?.length) return null;
    const explicit = /^PubMed检索\s*[:：]\s*([^\r\n]+)$/u.exec(turn.user.trim())?.[1]?.trim();
    const tool = turn.research_tool;
    if (tool && (tool.label !== "PubMed MCP · 查题录" || tool.status !== "no_results")) return null;
    const steps = turn.execution_trace?.steps || [];
    const search = steps.findLast(step => step.label === "PubMed MCP · 查题录" || step.label === "PubMed · 检索书目");
    if (search && window.KagentExecutionOutput.stateOf(search, "research", tool) === "no_results") {
      // Only the first output line is the host-recorded input. Later lines can contain external titles.
      const input = /^检索词 · ([^\r\n]+)/u.exec(search.output || "")?.[1];
      return explicit || input?.split(" → ")[0]?.trim();
    }
    if (explicit && !search && (tool || turn.answer === "PubMed 文献检索 · 共 0 条匹配，本次显示 0 条")) return explicit;
    return null;
  }

  function renderTurn(turn, finishLive = false) {
    const row = turnNode(turn.user);
    const hasVerifiedSources = Array.isArray(turn.source_urls) && turn.source_urls.length > 0;
    const replay = turn.mode === "replay";
    const literature = turn.action === "literature_search" && (turn.mode === "local" || hasVerifiedSources);
    const researchTool = turn.action === "research" && turn.research_tool;
    const verified = hasVerifiedSources || turn.agent_run || researchTool ? new Set(turn.source_urls || []) : null;
    const sourcedReport = turn.action === "job_report" && hasVerifiedSources;
    const pubmed = turn.action === "research" && turn.mode === "local" && /^PubMed 文献(?:检索|摘要)/u.test(turn.answer);
    const researchSources = turn.action === "research" && hasVerifiedSources;
    const replayLinks = replay && researchSources ? new Set() : null;
    const hasBibliography = literature || sourcedReport || pubmed || researchSources || Boolean(researchTool);
    const readAbstract = researchTool && !replay && typeof turn.request_id === "string" && receiptId.test(turn.request_id)
      ? (number, title) => {
        const button = element("button", "receipt-replay source-read-abstract", "读摘要");
        button.type = "button";
        button.setAttribute("aria-label", `读摘要 · 第 ${number} 篇 · ${title}`);
        const project = researchTool.pubmed_bibliography.project;
        if (project !== null) button.dataset.project = project;
        const action = {binding:{readFrom:turn.request_id}};
        button.onclick = () => {
          if (!button.disabled && !button.hidden && log.contains(button) && project === (history.state?.project?.path ?? null)) {
            submitTurn(`读第 ${number} 篇的摘要`, true, action);
          }
        };
        return button;
      } : null;
    const body = window.KagentAnswerView.render(turn, hasBibliography
      ? (line, notice) => sourceControl(line, verified, pubmed || researchSources, notice, replayLinks)
      : null, readAbstract, historyProject());
    row.append(element("span", "speaker agent", "OmicFlow"));
    const activity = runView.receipt(turn, finishLive);
    if (activity) row.append(activity);
    window.KagentLiteratureSummary.attach(row, turn);
    row.insertBefore(body, activity?.hasAttribute("data-discussion") ? activity : null);
    const plan = turn.mode === "research_plan" && turn.request_id;
    let provenance = "";
    if (replay) {
      provenance = "历史调研回执";
    } else if (turn.mode === "study_discovery") {
      provenance = "课题联合检索";
    } else if (!plan && !activity) {
      const source = pubmed ? "PubMed MCP" : literature ? "Crossref" : "";
      provenance = source ? `来源 · ${source}` : turn.mode === "local" ? "本地回复" : "模型回复";
    }
    const meta = element("div", "turn-meta", provenance);
    if (turn.mode === "hypothesis_plan" && turn.action === "research" && receiptId.test(turn.request_id)) {
      const open = element("button", "receipt-replay hypothesis-open", window.KagentLocale.text("查看假设与实验", "View hypotheses and experiment"));
      open.type = "button";
      open.dataset.en = "View hypotheses and experiment";
      open.onclick = () => {
        if (log.contains(open)) window.KagentHypotheses.open(turn.request_id, {projectPath:historyProject(), sessionId:activeSession});
      };
      meta.append(open);
    }
    const retryQuery = pubmedRetryQuery(turn);
    if (retryQuery) {
      const retry = element("button", "receipt-replay pubmed-retry", "重新检索 PubMed");
      retry.type = "button";
      retry.title = "使用原检索词重新查询 · " + retryQuery;
      retry.onclick = () => {
        if (log.contains(retry) && !retry.disabled) submitTurn("PubMed检索：" + retryQuery, true);
      };
      meta.append(retry);
    }
    if (plan) {
      const open = element("button", "receipt-replay", "研究计划");
      open.type = "button";
      open.onclick = () => window.OmicFlowTasks.open(turn.request_id, true);
      meta.append(open);
      const progress = element("button", "receipt-replay", "查看进度");
      progress.type = "button";
      progress.dataset.en = "View progress";
      progress.onclick = () => researchSidebar?.showTask(turn.request_id);
      meta.append(progress);
    }
    if (turn.evidence?.length) {
      const sources = element("details", "turn-sources", "");
      const items = document.createElement("ul");
      for (const item of turn.evidence) items.append(element("li", "", evidenceText(item)));
      sources.append(element("summary", "", `采样依据 · ${items.childElementCount} 条`), items);
      meta.append(sources);
    }
    if (meta.hasChildNodes()) row.append(meta);
    if (replayLinks?.size) {
      const copy = element("button", "copy-source-links", replayLinks.size === 1 ? "复制链接" : "复制全部链接");
      copy.type = "button";
      const status = element("span", "copy-source-status", "");
      status.setAttribute("role", "status");
      copy.onclick = async () => {
        copy.disabled = true;
        try {
          await navigator.clipboard.writeText([...replayLinks].join("\n"));
          status.textContent = `已复制 ${replayLinks.size} 条链接`;
        } catch {
          status.textContent = "复制失败，请手动复制上方链接。";
        } finally {
          copy.disabled = false;
        }
      };
      researchActions(row).append(copy, status);
    }
    if (!replay && hasVerifiedSources && (literature || researchSources || sourcedReport)) {
      const actions = researchActions(row);
      const notice = element("span", "preferred-source-notice", "");
      notice.setAttribute("role", "status");
      notice.hidden = true;
      if (turn.source_urls.length > 1) {
        const open = element("button", "preferred-source", "打开首选来源");
        open.type = "button";
        open.onclick = async () => {
          open.disabled = true;
          await openPreferred(turn.source_urls, notice, false);
          open.disabled = false;
        };
        actions.append(open);
      }
      actions.append(notice);
    }
    renderedTurns.set(row, {key:JSON.stringify(turn), turn, projectPath:historyProject()});
    return row;
  }

  function researchActions(row) {
    let actions = row.querySelector(".turn-research-actions");
    if (!actions) {
      actions = element("div", "turn-research-actions", "");
      row.append(actions);
    }
    return actions;
  }

  async function openPreferred(urls, notice, automatic) {
    notice.hidden = true;
    try {
      await invoke("open_preferred_research_source", {urls, automatic});
    } catch (reason) {
      notice.textContent = "打开首选来源失败 · " + reason;
      notice.hidden = false;
    }
  }

  const continuationActions = new Map([
    ["search", ["继续检索", "从上次停下的位置继续检索"]],
    ["review_abstracts", ["继续核对摘要", "继续核对已收录文献的摘要。"]],
    ["synthesize", ["整理调研结果", "根据已收录的文献整理调研结果。"]],
  ]);

  function bindContinuation(turn, row) {
    if (continuation && continuation.row === row) return;
    continuation?.button.remove();
    continuation = null;
    const origin = turn?.request_id;
    if (turn?.action !== "research" || turn.mode === "replay" || turn.research_tool?.can_continue !== true ||
        typeof origin !== "string" || !receiptId.test(origin)) return;
    const [label, description] = continuationActions.get(turn.continuation_intent) ??
      ["继续调研", "从已保存的进度继续调研。"];
    const button = element("button", "research-continue", label);
    button.type = "button";
    button.title = description;
    button.onclick = () => {
      if (!button.disabled && !button.hidden && log.contains(button) && continuation?.button === button) {
        submitTurn("继续检索", true, continuation);
      }
    };
    researchActions(row).prepend(button);
    continuation = {row, button, binding:{continueFrom:origin}, project:turn.research_tool.continuation_project ?? null};
  }

  function refreshLiteratureSummaries() {
    const inWorkspace = document.body.dataset.view === "workspace";
    const session = inWorkspace ? activeSession : null;
    const project = inWorkspace ? (history.state?.project?.path ?? null) : null;
    for (const row of log.children) window.KagentLiteratureSummary.refresh(row, session, project, controls);
  }

  function syncResearchSidebar() {
    const active = document.body.dataset.view === "workspace";
    const workspace = {
      active,
      projectPath:active ? history.state?.project?.path ?? null : null,
      sessionId:active ? activeSession : null,
      turns:active ? Array.from(log.children, row => renderedTurns.get(row)?.turn).filter(Boolean) : [],
    };
    researchSidebar?.update(workspace);
    window.KagentDesk.update(workspace);
    window.OmicFlowLab.update(workspace);
    window.OmicFlowJoint.sync(workspace, log, renderedTurns, sourceControl);
    window.KagentVoice?.update(workspace);
  }

  function publishSessionChange(previousSession) {
    if (previousSession !== activeSession) {
      document.dispatchEvent(new CustomEvent("kagent:chat-session-changed", {detail:{sessionId:activeSession}}));
    }
  }

  // A history refresh immediately follows a successful reply. Reuse the same
  // turn when its saved data matches, including its disclosure and focus state.
  function renderHistory(turns) {
    const existing = new Map();
    for (const row of log.children) {
      const key = renderedTurns.get(row)?.key;
      if (!key) continue;
      if (!existing.has(key)) existing.set(key, []);
      existing.get(key).push(row);
    }
    const rows = turns.map(turn => existing.get(JSON.stringify(turn))?.shift() || renderTurn(turn));
    if (log.children.length !== rows.length + 1 || rows.some((row, i) => log.children[i + 1] !== row)) {
      log.replaceChildren(empty, ...rows);
    }
    bindContinuation(turns.at(-1), rows.at(-1));
    refreshLiteratureSummaries();
  }

  function historyProject() {
    return document.body.dataset.view === "workspace" ? history.state?.project?.path ?? null : null;
  }

  async function loadHistory() {
    if (sending || historyRequest || clearing || activeSession === null) return;
    const projectPath = historyProject();
    const sessionId = activeSession;
    confirm.hidden = true;
    try {
      historyRequest = invoke("chat_history", {projectPath, sessionId});
      controls();
      const turns = await historyRequest;
      if (projectPath !== historyProject() || sessionId !== activeSession || pendingSession !== null) return;
      const following = log.scrollTop + log.clientHeight >= log.scrollHeight - 3;
      turnsByRequest = new Map(turns.map(turn => [turn.request_id, turn.user]));
      historyFailed = false;
      renderHistory(turns);
      syncResearchSidebar();
      empty.hidden = turns.length > 0;
      renderReceipts();
      reload.hidden = true;
      showError();
      if (following) log.scrollTop = log.scrollHeight;
      document.dispatchEvent(new Event("kagent:history-updated"));
      return true;
    } catch (reason) {
      if (projectPath !== historyProject() || sessionId !== activeSession || pendingSession !== null) return;
      historyFailed = true;
      showError(`读取对话失败 · ${reason}`);
      clear.hidden = reload.hidden = false;
    } finally {
      historyRequest = null;
      followListedSession();
      controls();
      if (!switching && projectPath !== historyProject()) void loadHistory();
    }
  }

  function reloadHistory() {
    if (chatBusy()) return;
    return sessionLoadFailed ? switchSession(activeSession) : loadHistory();
  }
  reload.onclick = reloadHistory;
  clear.onclick = () => {
    document.getElementById("clear-journal").checked = false;
    confirm.querySelector("span").textContent = multipleSessions
      ? "清空当前会话的对话记录？共享任务回执会保留。"
      : "清空对话和已结束的任务记录？进行中的任务会继续跟踪。";
    confirm.hidden = false;
    cancelClear.focus();
  };
  cancelClear.onclick = () => { confirm.hidden = true; clear.focus(); };
  doClear.onclick = async () => {
    if (doClear.disabled || confirm.hidden) return;
    clearing = true;
    controls();
    try {
      const clearJournal = document.getElementById("clear-journal").checked;
      await invoke("chat_clear", {sessionId:activeSession,clearJournal});
      window.KagentDesk.clear(activeSession,clearJournal);
      cleared++;
      draftRequest = undefined;
      historyFailed = false;
      const activePlans = new Set(receipts.filter(job => !finished(job)).map(job => job.request_id || job.operation));
      if (!multipleSessions) receipts = receipts.filter(job => activePlans.has(job.request_id || job.operation));
      turnsByRequest.clear();
      log.replaceChildren(empty);
      syncResearchSidebar();
      bindContinuation();
      empty.hidden = false;
      confirm.hidden = clear.hidden = reload.hidden = true;
      showError();
      renderReceipts();
      refreshJobs();
      document.dispatchEvent(new Event("kagent:history-updated"));
      question.focus();
    } catch (reason) {
      showError(`清空失败 · ${reason}`);
    } finally {
      clearing = false;
      followListedSession();
      controls();
    }
  };

  // Session selection is shared across desktop processes. Finish an in-flight
  // action against its original session before adopting the latest listing.
  function followListedSession() {
    if (pendingSession === null || sending || clearing || historyRequest || switching || savingModel) return;
    const next = pendingSession;
    pendingSession = null;
    if (next !== activeSession) void switchSession(next);
  }

  document.addEventListener("kagent:sessions-listed", event => {
    const changed = multipleSessions !== event.detail.multiple;
    multipleSessions = event.detail.multiple;
    if (changed) renderReceipts();
    const next = event.detail.active;
    if (!Number.isSafeInteger(next)) return;
    if (activeSession === null) {
      if (switching) return;
      activeSession = next;
      publishSessionChange(null);
      syncResearchSidebar();
      void loadHistory();
      void loadModelCatalog(false);
    } else {
      pendingSession = next === activeSession ? null : next;
      if (pendingSession !== null) confirm.hidden = true;
      followListedSession();
    }
    controls();
  });

  async function switchSession(id, expectedId) {
    // The sidebar can become interactive before the first transcript arrives.
    // loadHistory handles read errors and releases the request in either case.
    if (historyRequest && !switching) await historyRequest.catch(() => {});
    if (chatBusy() || savingModel) throw Error("当前对话正在处理，请稍后切换。");
    switching = true;
    confirm.hidden = true;
    controls();
    try {
      const previous = activeSession;
      // Only an explicit selection changes the database's active session.
      const next = expectedId === undefined ? id : await invoke("chat_select_session", {id, expectedId});
      if (next !== previous) {
        if (question.value || draftRequest || attachment) drafts.set(previous, captureDraft());
        else drafts.delete(previous);
        restoreDraft(drafts.get(next));
      }
      activeSession = next;
      resumeInterruptedDraft();
      window.KagentLiteratureSummary.close();
      publishSessionChange(previous);
      turnsByRequest.clear();
      log.replaceChildren(empty);
      syncResearchSidebar();
      bindContinuation();
      empty.hidden = false;
      renderReceipts();
      selectedModel = null;
      renderModelSelection();
      const [historyReady, modelReady] = await Promise.all([loadHistory(), loadModelCatalog(false)]);
      sessionLoadFailed = !historyReady || !modelReady;
      if (sessionLoadFailed) {
        reload.hidden = false;
        if (historyReady) showError(modelError.textContent);
      }
    } finally {
      switching = false;
      followListedSession();
      controls();
    }
  }
  function clearAssistant() {
    attachment = undefined;
    controls();
  }
  function focusTurn(requestId, {projectPath, sessionId}) {
    if (!requestId || document.body.dataset.view !== "workspace" || sessionId !== activeSession ||
        projectPath !== (history.state?.project?.path ?? null)) return false;
    const matches = Array.from(log.children).filter(row => {
      const turn = renderedTurns.get(row)?.turn;
      return turn?.request_id === requestId && turn.mode !== "replay";
    });
    if (matches.length !== 1) return false;
    window.KagentDesk.close();
    const tools = window.KagentWorkspaceTools;
    if (tools.compact) tools.close({restoreFocus:false});
    const row = matches[0];
    row.tabIndex = -1;
    row.focus({preventScroll:true});
    row.scrollIntoView({block:"nearest", inline:"nearest"});
    return true;
  }
  document.getElementById("chat-assistant-chip").addEventListener("click", () => {
    clearAssistant();
    question.focus();
  });
  window.KagentChat = {
    literatureAnswer,
    sourceControl,
    get sessionId() { return activeSession; },
    get readyForVoice() { return !chatBusy() && !sessionUnavailable(); },
    sendSpoken(text,voiceId,utteranceId,binding) {
      return submitTurn(text,true,{voiceId,utteranceId,binding});
    },
    focusTurn,
    draftContext,
    recordDraftFile,
    clearAssistant,
    attachAssistant(profile, material = "") {
      if (templateToggle.disabled || document.body.dataset.view !== "workspace") throw Error("请先进入可编辑的对话。");
      if (!["workflow", "specialist", "acp"].includes(profile.kind) || !profile.id || !profile.title) throw Error("所选配置无效。");
      attachment = {kind:profile.kind, id:profile.id, title:profile.title};
      attachmentProject = history.state?.project?.path ?? null;
      if (material && question.value.trim() !== material.trim()) {
        question.value += (question.value.trim() ? "\n\n" : "") + material;
      }
      setTemplatesOpen(false);
      question.dispatchEvent(new Event("input", {bubbles:true}));
      question.focus();
    },
    selectSession: switchSession,
  };
  function addChoices() {
    return Array.from(addPages.get(addPage).querySelectorAll('[role="menuitem"]:not(:disabled)'));
  }

  function showAddPage(name, focus = true) {
    addPage = name;
    for (const [id, page] of addPages) page.hidden = id !== name;
    for (const [id, opener] of addPageOpeners) opener.setAttribute("aria-expanded", String(id === name));
    templates.scrollTop = 0;
    if (focus) addChoices()[0]?.focus({preventScroll:true});
  }

  function setTemplatesOpen(open) {
    if (open) setModelPickerOpen(false);
    templates.hidden = !open;
    templateToggle.setAttribute("aria-expanded", String(open));
    showAddPage("actions", open);
  }

  let providerNames = {local:"本地", deepseek:"DeepSeek", anthropic:"Anthropic"};
  function sameModel(a, b) {
    return a && b && a.provider === b.provider && a.model === b.model && (a.base_url || "") === (b.base_url || "");
  }
  function optionSelection(button) {
    const selection = {provider:button.dataset.provider, model:button.dataset.model || null};
    if (button.dataset.endpoint) selection.base_url = button.dataset.endpoint;
    return selection;
  }

  function modelMessage(node, message) {
    node.textContent = message;
    node.hidden = !message;
  }

  function renderModelSelection() {
    const current = modelOptions.find(option => sameModel(option, selectedModel));
    const label = current?.label || selectedModel?.model || (selectedModel?.provider === "local" ? "本地模式" : "选择模型");
    const provider = selectedModel && selectedModel.provider !== "local" ? providerNames[selectedModel.provider] : "";
    dock.querySelector("#chat-model-name").textContent = label;
    modelMessage(dock.querySelector("#chat-model-provider"), provider || "");
    const description = selectedModel ? `选择模型，当前为 ${label}${provider ? " · " + provider : ""}` : "选择模型";
    modelToggle.setAttribute("aria-label", description);
    modelToggle.title = description;
    for (const button of modelList.querySelectorAll("button")) {
      const selected = sameModel(optionSelection(button), selectedModel);
      button.setAttribute("aria-pressed", String(selected));
      button.setAttribute("aria-disabled", String(savingModel));
    }
    modelRefresh.disabled = savingModel || refreshingModels;
  }

  function renderModelList() {
    const focused = modelList.contains(document.activeElement) ? optionSelection(document.activeElement) : null;
    const groups = [];
    const query = modelSearch.value.trim().toLowerCase();
    for (const provider of new Set(modelOptions.map(option => option.provider))) {
      const name = providerNames[provider] || provider;
      const options = modelOptions.filter(option => option.provider === provider &&
        [option.model, option.label, provider, name, option.base_url].join(" ").toLowerCase().includes(query));
      if (!options.length) continue;
      const group = element("div", "model-group", "");
      group.append(element("h3", "", name));
      for (const option of options) {
        const button = element("button", "model-option", option.label);
        button.type = "button";
        button.dataset.provider = provider;
        button.dataset.model = option.model || "";
        if (option.base_url) {
          button.dataset.endpoint = option.base_url;
          button.append(element("small", "model-endpoint", option.base_url));
        }
        button.title = [option.model || option.label, option.base_url].filter(Boolean).join(" · ");
        group.append(button);
      }
      groups.push(group);
    }
    modelList.replaceChildren(...groups);
    if (query && !groups.length) modelList.append(element("p", "model-empty", "没有匹配的模型。"));
    renderModelSelection();
    if (focused && !modelPicker.hidden) {
      const replacement = Array.from(modelList.querySelectorAll("button")).find(button =>
        sameModel(optionSelection(button), focused));
      (replacement || modelToggle).focus({preventScroll:true});
    }
  }

  async function loadModelCatalog(refresh) {
    const sequence = ++nextCatalog;
    const version = selectionVersion;
    if (refresh) {
      refreshingModels = true;
      discoveredModels = true;
      modelRefresh.disabled = true;
      modelMessage(modelError, "");
      modelMessage(modelStatus, "正在刷新模型列表…");
    }
    try {
      const catalog = await invoke("chat_model_catalog", {refresh});
      if (sequence !== nextCatalog) return;
      modelOptions = catalog.options;
      for (const entry of catalog.providers || []) providerNames[entry.id] = entry.label;
      // A discovery response may arrive after the user has saved a new selection.
      if (version === selectionVersion && !savingModel) selectedModel = catalog.selected;
      modelMessage(modelNotices, catalog.notices.join("\n"));
      renderModelList();
      publishDraftContext();
      return true;
    } catch (reason) {
      if (sequence === nextCatalog) modelMessage(modelError, `读取模型列表失败 · ${reason}`);
    } finally {
      if (refresh) {
        refreshingModels = false;
        modelRefresh.disabled = savingModel;
        if (!savingModel) modelMessage(modelStatus, "");
      } else {
        loadingInitialModel = false;
        controls();
      }
    }
  }

  function setModelPickerOpen(open) {
    modelPicker.hidden = !open;
    modelToggle.setAttribute("aria-expanded", String(open));
    if (!open) return;
    setTemplatesOpen(false);
    modelSearch.value = "";
    renderModelList();
    modelSearch.focus({preventScroll:true});
    if (!discoveredModels) loadModelCatalog(true);
  }

  modelToggle.addEventListener("click", () => setModelPickerOpen(modelPicker.hidden));
  modelSearch.addEventListener("input", renderModelList);
  modelSearch.addEventListener("keydown", event => {
    if (event.key !== "Enter" || event.isComposing || event.keyCode === 229) return;
    event.preventDefault();
    if (!event.repeat && modelSearch.value.trim()) modelList.querySelector(".model-option")?.click();
  });
  dock.querySelector("#chat-model-settings").addEventListener("click", () => {
    setModelPickerOpen(false);
    window.KagentSettings.open("models");
  });
  modelRefresh.addEventListener("click", () => loadModelCatalog(true));
  async function persistModel(command, selection, previous) {
    if (savingModel) throw Error("模型选择正在保存。");
    savingModel = true;
    selectionVersion++;
    document.dispatchEvent(new Event("kagent:model-saving"));
    modelMessage(modelError, "");
    modelMessage(modelStatus, "正在切换模型…");
    controls();
    renderModelSelection();
    try {
      selectedModel = await invoke(command, {selection, previous, sessionId:activeSession});
      selectionVersion++;
      return selectedModel;
    } finally {
      savingModel = false;
      followListedSession();
      modelMessage(modelStatus, refreshingModels ? "正在刷新模型列表…" : "");
      renderModelSelection();
      controls();
      document.dispatchEvent(new Event("kagent:model-saving"));
    }
  }
  modelList.addEventListener("click", async event => {
    const button = event.target.closest("button");
    if (!button || savingModel) return;
    try {
      await persistModel("chat_set_model", optionSelection(button));
      if (!modelPicker.hidden) {
        setModelPickerOpen(false);
        question.focus({preventScroll:true});
      }
    } catch (reason) {
      modelMessage(modelError, `切换模型失败 · ${reason}`);
      if (modelPicker.hidden) showError(modelError.textContent);
    }
  });

  const modelTools = modelToggle.parentElement;
  window.KagentModels = {
    get saving() { return savingModel; },
    get options() { return modelOptions; },
    select(selection) { return persistModel("chat_set_model", selection); },
    async configure(selection, original) {
      const previous = selectedModel;
      const saved = await persistModel("chat_add_model", selection, original);
      if (["custom", "ollama"].includes(saved.provider) &&
        (saved.provider !== previous?.provider || saved.base_url !== previous?.base_url)) discoveredModels = false;
      // Finishing the save can start a queued switch, which already reloads the catalog.
      if (!switching) loadModelCatalog(false);
      return saved;
    },
  };
  document.addEventListener("kagent:model-directory-refreshed", () => {
    discoveredModels = true;
    modelMessage(modelError, "");
    loadModelCatalog(false);
  });
  document.addEventListener("kagent:model-credentials-changed", () => {
    discoveredModels = false;
    loadModelCatalog(false);
  });
  modelTools.addEventListener("keydown", event => {
    if (event.key === "Escape" && !modelPicker.hidden) {
      event.preventDefault();
      setModelPickerOpen(false);
      modelToggle.focus();
    } else if (["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key) &&
      !(event.target === modelSearch && ["Home", "End"].includes(event.key))) {
      event.preventDefault();
      if (modelPicker.hidden) setModelPickerOpen(true);
      const options = Array.from(modelList.querySelectorAll("button"));
      if (!options.length) return;
      const current = options.indexOf(document.activeElement);
      const last = options.length - 1;
      const position = {Home:0, End:last, ArrowUp:current <= 0 ? last : current - 1,
        ArrowDown:current === last ? 0 : current + 1}[event.key];
      options[position].focus();
    }
  });
  modelTools.addEventListener("focusout", event => {
    if (event.relatedTarget && !modelTools.contains(event.relatedTarget)) setModelPickerOpen(false);
  });

  templateToggle.addEventListener("click", () => setTemplatesOpen(templates.hidden));
  empty.querySelector("#chat-welcome-question").addEventListener("click", () => {
    question.focus();
    if (question.readOnly || question.value) return;
    const topic = window.KagentLocale.text("研究主题", "research topic");
    const draft = window.KagentLocale.text(
      "我想研究「研究主题」。请帮我把它细化为一个可检验的问题。",
      "Help me frame a testable question about “research topic”."
    );
    question.setRangeText(draft, 0, 0, "end");
    const start = draft.indexOf(topic);
    question.setSelectionRange(start, start + topic.length);
    question.dispatchEvent(new Event("input", {bubbles:true}));
  });
  welcomeMaterials.addEventListener("click", () => window.KagentFiles.pickForChat());
  document.addEventListener("kagent:project-opened", event => {
    const project = event.detail;
    if (attachmentProject !== (project?.path ?? null)) attachment = undefined;
    if (!sending) resumeInterruptedDraft();
    setTemplatesOpen(false);
    controls();
    for (const button of dock.querySelectorAll("[data-local-catalog]")) {
      button.dataset.draft = `在本机的 "${project?.path ?? "C:\\papers"}" 整理文献目录`;
      button.title = project?.path ?? "";
      button.replaceChildren(button.querySelector(".task-icon"), project ? "整理此项目文献" : "整理本机文献");
    }
  });
  function insertExample(event) {
    if (event.target.closest("button[data-iterate]") && !templateToggle.disabled) {
      question.value = "调研文献：" + question.value.replace(literaturePrefix, "").trim();
      question.setSelectionRange(question.value.length, question.value.length);
      setTemplatesOpen(false);
      question.focus();
      question.dispatchEvent(new Event("input", {bubbles:true}));
      return;
    }
    const choice = event.target.closest("button[data-draft]");
    if (!choice || templateToggle.disabled) return;
    const draft = choice.dataset.draftEn ? window.KagentLocale.text(choice.dataset.draft, choice.dataset.draftEn) : choice.dataset.draft;
    question.setRangeText(draft, question.selectionStart, question.selectionEnd, "end");
    setTemplatesOpen(false);
    question.focus();
    question.dispatchEvent(new Event("input", {bubbles: true}));
    if (choice.hasAttribute("data-requires-model") && (!selectedModel || selectedModel.provider === "local")) {
      setModelPickerOpen(true);
    }
  }
  projectFile.addEventListener("click", () => {
    if (!projectFile.disabled) window.KagentFiles.pickForChat();
  });
  projectDirectory.addEventListener("click", () => {
    const path = history.state?.project?.path;
    if (!path || projectDirectory.disabled) return;
    question.setRangeText(path, question.selectionStart, question.selectionEnd, "end");
    question.focus({preventScroll:true});
    question.dispatchEvent(new Event("input", {bubbles:true}));
  });
  dock.querySelector("#chat-add-task-history").addEventListener("click", () => window.OmicFlowTasks.open(null));
  dock.querySelector("#choose-specialist").addEventListener("click", () => window.KagentSettings.open("specialists"));

  function closeAddMenu() {
    setTemplatesOpen(false);
    templateToggle.focus({preventScroll:true});
  }

  function backToAddActions() {
    const opener = addPageOpeners.get(addPage);
    showAddPage("actions", false);
    opener?.focus({preventScroll:true});
  }

  // Close before the destination opens so a dialog can restore focus to the plus button.
  templates.addEventListener("click", event => {
    if (!templates.hidden && event.target.closest("[data-add-dismiss]")) closeAddMenu();
  }, {capture:true});
  templates.addEventListener("click", event => {
    const button = event.target.closest('[role="menuitem"]');
    if (!button || button.disabled || templateToggle.disabled) return;
    if (button.dataset.addView) showAddPage(button.dataset.addView);
    else if (button.hasAttribute("data-add-back")) backToAddActions();
    else insertExample(event);
  });
  jobList.addEventListener("click", insertExample);
  const templateTools = templateToggle.parentElement;
  templateTools.addEventListener("keydown", event => {
    const {key, target} = event;
    if (target === templateToggle && (key === "ArrowDown" || key === "ArrowUp")) {
      event.preventDefault();
      setTemplatesOpen(true);
      if (key === "ArrowUp") addChoices().at(-1)?.focus();
      return;
    }
    if (templates.hidden) return;
    if (key === "Tab") { closeAddMenu(); return; }
    if (key === "Escape" || (key === "ArrowLeft" && addPage !== "actions")) {
      if (addPage === "actions") closeAddMenu();
      else backToAddActions();
    } else if (key === "ArrowRight" && target.dataset.addView) {
      showAddPage(target.dataset.addView);
    } else if (["ArrowDown", "ArrowUp", "Home", "End"].includes(key)) {
      const choices = addChoices();
      const index = choices.indexOf(target);
      const last = choices.length - 1;
      const next = {ArrowDown:index >= last ? 0 : index + 1, ArrowUp:index <= 0 ? last : index - 1, Home:0, End:last}[key];
      choices[next]?.focus();
    } else return;
    event.preventDefault();
  });
  templateTools.addEventListener("focusout", event => {
    if (!templates.hidden && event.relatedTarget && !templateTools.contains(event.relatedTarget)) setTemplatesOpen(false);
  });
  document.addEventListener("pointerdown", event => {
    if (!templates.hidden && !templateTools.contains(event.target)) setTemplatesOpen(false);
    if (!modelPicker.hidden && !modelTools.contains(event.target)) setModelPickerOpen(false);
  });

  question.addEventListener("input", controls);
  question.addEventListener("compositionstart", () => { composing = true; });
  question.addEventListener("compositionend", () => { composing = false; });
  question.addEventListener("keydown", event => {
    if (event.key !== "Enter" || event.shiftKey || event.isComposing || composing || event.keyCode === 229) return;
    if (document.documentElement.dataset.sendKey === "ctrl-enter" && !(event.ctrlKey || event.metaKey)) return;
    event.preventDefault();
    if (!send.disabled && !event.repeat) form.requestSubmit();
  });
  form.onsubmit = event => {
    event.preventDefault();
    const draft = question.value.trim();
    if (composing || !draft || send.disabled) return;
    const projectPath = historyProject();
    updateFileReferences();
    const inline = fileReferences.filter(reference => reference.projectPath === projectPath);
    const message = composerFiles.message(draft, {projectPath, sessionId:activeSession}, inline);
    return submitTurn(message, false);
  };

  async function submitTurn(draft, fromHistory, sourceAction) {
    if (chatBusy() || sessionUnavailable()) return;
    const sessionId = activeSession;
    const projectPath = historyProject();
    const scopeKey = draftScopeKey(projectPath, sessionId);
    const currentScope = () => document.body.dataset.view === "workspace" &&
      projectPath === historyProject() && sessionId === activeSession;
    const snapshot = fromHistory ? null : captureDraft();
    const spoken = sourceAction?.voiceId;
    let response;
    const maxIterations = !fromHistory && !reviewBudget.hidden && reviewLimit.value ? reviewLimit.valueAsNumber : undefined;
    let request = fromHistory ? sourceAction?.request : snapshot.request;
    const modelSelection = selectedModel ?? {provider:"local", model:null};
    // Keep notebook material out of the general command planner. With no
    // explicit assistant, the built-in reviewer gives a text-only response.
    const attached = snapshot?.attachment ?? (snapshot && composerFiles.notebook({projectPath, sessionId})
      ? {kind:"specialist", id:"methods-reviewer"} : undefined);
    const workflowId = attached?.kind === "workflow" ? attached.id : undefined;
    const specialistId = attached?.kind === "specialist" ? attached.id : undefined;
    const acpId = attached?.kind === "acp" ? attached.id : undefined;
    sending = true;
    if (snapshot) {
      interruptedDrafts.delete(scopeKey);
      submittedDraft = snapshot;
      question.value = "";
      trackedDraft = "";
      fileReferences = [];
      draftRequest = undefined;
    }
    function keepSubmittedDraft(retry) {
      if (!snapshot) return;
      const saved = {...snapshot, request:retry};
      if (currentScope() && !question.value) restoreDraft(saved);
      else interruptedDrafts.set(scopeKey, saved);
    }
    confirm.hidden = true;
    controls();
    showError();
    empty.hidden = true;
    const pending = turnNode(draft);
    failedAttempt?.remove();
    failedAttempt = null;
    log.append(pending);
    runView.start(pending);
    log.scrollTop = log.scrollHeight;
    try {
      const review = literaturePrefix.exec(draft)?.[1] === "调研文献";
      const reading = /^(?:论文精读|方法审读|论文对读|论文筛选)\s*[:：]/u.test(draft);
      const research = Boolean(attached) || reading || review || planPrefix.test(draft);
      const projectChanged = request && request.projectPath !== projectPath;
      const modelChanged = !acpId && request && !sameModel(request.modelSelection, modelSelection);
      let changedScope = (research && (projectChanged || modelChanged)) || (projectChanged && exportPrefix.test(draft));
      if (!changedScope && request?.question === draft && (projectChanged || modelChanged)) {
        // Registered experiments also use the research action. A different model
        // must still recover the original run (or seed group) in this project.
        const receipts = await invoke("chat_history", {requestId:request.requestId, sessionId});
        changedScope = receipts.some(turn => turn.request_id === request.requestId && turn.action === "research" &&
          (projectChanged || turn.mode !== "registered_experiment"));
      }
      if (request?.question !== draft || request.maxIterations !== maxIterations ||
          request.workflowId !== workflowId || request.specialistId !== specialistId || request.acpId !== acpId || changedScope) {
        request = {question:draft, requestId:sourceAction?.utteranceId || crypto.randomUUID(), maxIterations, projectPath, modelSelection, workflowId, specialistId, acpId};
        if (spoken) request.voiceId=spoken;
      }
      if (sourceAction) sourceAction.request = request;
      const subscription = runView.begin(request.requestId, projectPath, sessionId, draft);
      if (subscription) await subscription;
      const turn = await invoke("chat_send", {...request, ...sourceAction?.binding, modelSelection, projectPath, sessionId})
        .finally(() => {
          if (projectPath) document.dispatchEvent(new CustomEvent("kagent:project-context-updated", {detail:{projectPath, sessionId}}));
        });
      if (sourceAction) sourceAction.request = undefined;
      response = turn;
      const following = log.scrollTop + log.clientHeight >= log.scrollHeight - 3;
      turnsByRequest.set(turn.request_id || request.requestId, turn.user);
      const row = currentScope() ? renderTurn(turn, true) : null;
      if (row) pending.replaceWith(row);
      else pending.remove();
      syncResearchSidebar();
      const sourceNotice = row?.querySelector(".preferred-source-notice");
      if (!spoken && sourceNotice && turn.action !== "job_report" && turn.agent_run?.stop_reason !== "user_stopped" && sessionId === activeSession &&
          document.body.dataset.view === "workspace" && projectPath === (history.state?.project?.path ?? null)) {
        openPreferred(turn.source_urls, sourceNotice, true);
      }
      if (row) bindContinuation(turn, row);
      refreshLiteratureSummaries();
      clear.hidden = false;
      if (snapshot) {
        if (turn.agent_run?.stop_reason === "user_stopped") {
          keepSubmittedDraft();
        } else {
          if (currentScope() && !question.value) {
            reviewLimit.value = "";
            if (!acpId) attachment = undefined;
          }
          composerFiles.clear({projectPath, sessionId});
        }
      }
      document.dispatchEvent(new Event("kagent:history-updated"));
      if (turn.action === "job_report") document.dispatchEvent(new Event("kagent:task-receipt"));
      refreshJobs();
      if (following) log.scrollTop = log.scrollHeight;
    } catch (reason) {
      keepSubmittedDraft(request);
      runView.fail(reason);
      pending.dataset.failedRequest = request?.requestId || "";
      failedAttempt = pending;
      empty.hidden = log.childElementCount > 1;
      reload.hidden = false;
      showError(`发送失败 · ${reason}`);
    } finally {
      runView.end();
      submittedDraft = undefined;
      sending = false;
      followListedSession();
      controls();
      if (sourceAction && document.body.dataset.view === "workspace" && document.activeElement === document.body) {
        question.focus({preventScroll:true});
      }
    }
    if (!currentScope() || (!question.value && !failedAttempt)) loadHistory();
    return response;
  }
  for (const event of ["kagent:project-opened", "kagent:workspace-left"]) {
    document.addEventListener(event, () => {
      refreshJobs();
      window.KagentLiteratureSummary.close();
      // Project history loads asynchronously. Drop the previous project's
      // passages immediately, including when the next history read fails.
      for (const row of [...log.children]) {
        const saved = renderedTurns.get(row);
        if (!saved) {
          // An in-flight receipt can still be updated by the old project.
          if (row.querySelector(".agent-run-progress") || row.dataset.failedRequest != null) row.remove();
          continue;
        }
        if (saved.projectPath === historyProject()) continue;
        if (saved.turn.joint_origin) {
          row.remove();
          continue;
        }
        if (row.querySelector(".agent-dispatch, .database-search-batches")) {
          row.querySelector(".agent-run-receipt")?.remove();
          saved.key = null;
        }
        if (!saved.turn.research_tool?.source_evidence?.claims?.length) continue;
        row.querySelector(".claim-review")?.remove();
        for (const jump of row.querySelectorAll(".claim-jump")) jump.replaceWith(jump.textContent);
        saved.key = null;
      }
      refreshLiteratureSummaries();
      syncResearchSidebar();
      publishDraftContext();
      queueMicrotask(reloadHistory);
    });
  }
  document.addEventListener("kagent:composer-files-updated", controls);
  controls();
  document.addEventListener("visibilitychange", refreshJobs);
  refreshJobs();
})();
