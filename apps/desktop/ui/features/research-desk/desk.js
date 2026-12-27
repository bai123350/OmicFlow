"use strict";

(() => {
  const {key,kindName,collect} = window.KagentDeskRecords;
  const tr = (zh,en) => window.KagentLocale.text(zh,en);
  const invoke = (cmd,args) => window.KagentNavigation.invoke(cmd,args);
  const get = id => document.getElementById("desk-" + id);
  const desk = document.getElementById("research-desk");
  const toggle = get("toggle");
  const chatInput = document.getElementById("chat-question");
  const kind = get("kind"), text = get("text"), filter = get("filter");
  const scopes = new Map();
  let scope = null, draft, turns = [], journal, records = new Map();
  let runs = [], plans = [], page = 1, historyPage = 1, loading = false;
  let version = 0;
  const prompts = {
    question:["要回答什么问题？哪些结果会改变你的判断？","What do you want to find out? What would change your view?"],
    interpretation:["哪些结果支持或质疑你的解释？还缺什么证据？","What supports or challenges the interpretation? What is missing?"],
    plan:["记录待验证的预测、判定标准与负责人。","Record your prediction, decision criteria and reviewer."],
    observation:["记录观察日期、样本或批次、实际结果和偏差。","Record the date, sample or batch, observations and deviations."],
    review:["写下复核依据、不确定性和下一步决定。","Record the basis for your decision, uncertainties and next steps."],
  };

  function el(tag, value, css = "") {
    const node = document.createElement(tag);
    node.className = css;
    node.textContent = value;
    node.translate = false;
    return node;
  }
  function button(value, css, handler) {
    const node = el("button",value,css);
    node.type = "button";
    node.onclick = handler;
    return node;
  }
  function status(message = "",error = false) {
    get("status").textContent = message;
    get("status").classList.toggle("desk-warning",error);
  }
  function controls() {
    const busy = Boolean(draft?.saving);
    get("save").disabled = busy || loading || !journal || !text.value.trim();
    get("refresh").disabled = loading || busy;
    get("edit-question").disabled = busy || loading || !journal;
    text.disabled = kind.disabled = busy;
    text.placeholder = tr(...prompts[kind.value]);
    desk.setAttribute("aria-busy",String(loading || busy));
  }
  function viewRecord(record) {
    if (!scope || !records.has(key(record))) return;
    if (record.kind === "analysis") return window.KagentExperiments.showRun(record.id,scope);
    if (record.kind === "hypothesis") return window.KagentHypotheses.open(record.id,scope);
    if (!window.KagentChat.focusTurn(record.requestId,scope)) {
      status(tr("当前对话中未找到唯一对应的原始记录。","The original record could not be uniquely located."),true);
      return;
    }
    if (record.kind === "literature") {
      if (!window.KagentResearchSidebar.showCitation(record.turn,record.number,{returnFocus:document.activeElement})) {
        window.KagentAnswerView.focusSource(record.turn,record.number);
      }
    }
  }
  function markLinks() {
    const chips = [];
    for (const [id,link] of draft.links) {
      const chip = button(kindName(link.kind) + " · " + link.title + " ×","desk-chip",() => {
        if (draft.saving) return;
        draft.links.delete(id);
        markLinks();
      });
      chip.title = tr("移除关联","Remove link");
      chips.push(chip);
    }
    if (!chips.length) chips.push(el("span",tr("从证据与运行中选择关联项，可选。","Optionally link records from Evidence and runs."),"desk-small"));
    get("links").replaceChildren(...chips);
    for (const button of get("sources").querySelectorAll(".desk-link")) {
      const linked = draft.links.has(button.dataset.key);
      button.setAttribute("aria-pressed",String(linked));
      button.textContent = linked ? tr("已关联","Linked") : tr("关联","Link");
    }
  }
  function linkRecord(record) {
    if (draft.saving) return;
    const id = key(record);
    if (draft.links.has(id)) draft.links.delete(id);
    else {
      if (draft.links.size >= 8) return status(tr("每条日志最多关联 8 项。","Up to eight links per entry."),true);
      draft.links.set(id,{kind:record.kind,id:record.id,title:record.title});
    }
    markLinks();
  }
  function renderSources() {
    records = collect(scope,turns,runs,plans);
    const all = [...records.values()];
    const attention = all.filter(row => row.attention);
    const rows = filter.value === "attention" ? attention : filter.value === "all" ? all :
      all.filter(row => row.kind === filter.value);
    get("counts").textContent = tr(all.length + " 项记录 · " + attention.length + " 项待复核",
      all.length + " records · " + attention.length + " for review");
    const visible = rows.slice(0,12*page);
    const list = visible.map(record => {
      const item = el("article","","desk-record");
      item.dataset.kind = record.kind;
      const head = el("div","","desk-row");
      const label = el("span",kindName(record.kind),"desk-type");
      const link = button("","desk-link",() => linkRecord(record));
      link.dataset.key = key(record);
      link.setAttribute("aria-label",tr("关联到日志","Link to journal") + " · " + record.title);
      head.append(label,link);
      const jump = button(record.title,"desk-jump",() => viewRecord(record));
      jump.title = tr("查看原始记录","View original record") + " · " + record.id;
      const note = el("p",record.note,"desk-small");
      if (record.attention) note.classList.add("desk-warning");
      item.append(head,jump,note);
      return item;
    });
    if (!list.length) list.push(el("p",all.length ? tr("没有匹配的记录。","No matching records.") :
      tr("在这个项目和会话里检索文献或运行分析后，可在这里复核并关联原始记录。",
        "Review and link records after searching or running analyses in this project and chat."),"desk-empty"));
    get("sources").replaceChildren(...list);
    window.KagentHypothesisResult.disclose(scope,visible.filter(r=>r.kind==="analysis"&&!r.attention&&
      Object.keys(r.run.receipt.metrics||{}).length).map(r=>r.id),get("sources"));
    get("more").hidden = rows.length <= page*12;
    markLinks();
  }
  function renderJournal() {
    get("question").textContent = journal?.question || (journal
      ? tr("先写下想验证的研究问题","Define a research question")
      : tr("课题日志不可用","Journal unavailable"));
    const entries = journal?.entries || [];
    get("entries").replaceChildren(...entries.slice(0,historyPage*12).map((entry,index) => {
      const item = el("li","","desk-note");
      const header = el("div","","desk-row");
      const stamp = el("time",new Date(entry.created_at).toLocaleString(),"desk-small");
      stamp.dateTime = entry.created_at;
      const category = [...kind.options].find(option => option.value === entry.kind)?.textContent;
      header.append(el("strong",category),stamp);
      item.append(header,el("p",entry.text));
      for (const link of entry.links) {
        const record = records.get(key(link));
        const jump = button(kindName(link.kind) + " · " + link.title,"desk-reference",() => viewRecord(record));
        jump.dataset.kind = link.kind;
        jump.title = link.id;
        if (!record) {
          jump.disabled = true;
          jump.textContent += tr("（原记录不可用）"," (original unavailable)");
        }
        item.append(jump);
      }
      if (entry.links.length) {
        const question = entries.slice(index).find(row => row.kind === "question")?.text;
        const sheet=window.KagentDeskReview.panel(entry,category,question,records);
        const shown=entry.links.map(link=>records.get(key(link))).filter(r=>r?.kind==="analysis"&&!r.attention)
          .map(r=>r.id);
        sheet.ontoggle=()=>{if(sheet.open&&sheet.isConnected&&scope)window.KagentHypothesisResult.disclose(scope,shown,sheet);};
        item.append(sheet);
      }
      return item;
    }));
    get("older").hidden = entries.length <= historyPage*12;
  }
  async function refresh() {
    if (!scope || desk.hidden || draft.saving) return;
    const current = ++version;
    void window.KagentStudies.refresh(scope);
    loading = true;
    controls();
    const alert = get("alert");
    alert.hidden = false;
    alert.textContent = tr("正在读取本地记录…","Reading local records…");
    const [notes,analyses,hypotheses] = await Promise.allSettled([
      invoke("research_journal",scope),invoke("registered_experiment_runs",scope),invoke("hypothesis_plan_history",scope),
    ]);
    if (current !== version) return;
    const errors = [notes,analyses,hypotheses].filter(result => result.status === "rejected");
    alert.textContent = errors.map(result => String(result.reason)).join(" · ");
    alert.hidden = !errors.length;
    journal = notes.value;
    runs = analyses.value || [];
    plans = hypotheses.value || [];
    if (journal && !draft.kind && !draft.text) kind.value = journal.question ? "interpretation" : "question";
    loading = false;
    renderSources();
    renderJournal();
    controls();
  }
  function open() {
    if (!scope || !desk.hidden) return;
    document.getElementById("chat-confirm").hidden = true;
    toggle.setAttribute("aria-expanded","true");
    toggle.textContent = tr("返回对话","Back to chat");
    get("heading").textContent = tr("课题工作台","Research desk");
    desk.hidden = false;
    get("scope").textContent = tr("会话 ","Chat ") + scope.sessionId;
    kind.value = draft.kind || "question";
    text.value = draft.text;
    get("question").textContent = tr("课题工作台","Research desk");
    get("question").focus({preventScroll:true});
    desk.scrollTop = 0;
    if (draft.saving) controls();
    else void refresh();
  }
  function close() {
    if (desk.hidden) return;
    ++version;
    window.KagentStudies.reset();
    desk.hidden = true;
    toggle.setAttribute("aria-expanded","false");
    toggle.textContent = tr("课题工作台","Research desk");
    get("heading").textContent = tr("科研对话","Research chat");
    get("question").textContent = get("scope").textContent = get("counts").textContent = "";
    get("alert").textContent = text.value = "";
    for (const id of ["sources","entries","links"]) get(id).replaceChildren();
    status();
    records.clear();
    runs = plans = [];
    journal = null;
    loading = false;
    if (desk.contains(document.activeElement)) toggle.focus();
  }
  function clear(sessionId,clearJournal) {
    close();
    for (const [id,value] of scopes) {
      if (value.sessionId !== sessionId) continue;
      if (clearJournal) scopes.delete(id);
      else value.links.clear();
    }
    scope = draft = null;
    turns = [];
  }
  function update({projectPath,sessionId,turns:historyTurns}) {
    const visible = Boolean(projectPath && Number.isSafeInteger(sessionId));
    toggle.hidden = get("welcome").hidden = !visible;
    if (!visible || projectPath !== scope?.projectPath || sessionId !== scope?.sessionId) {
      close();
      scope = visible ? {projectPath,sessionId} : null;
      draft = null;
      filter.value = "all";
      page = historyPage = 1;
      if (visible) {
        const id = JSON.stringify(scope);
        if (!scopes.has(id)) scopes.set(id,{sessionId,kind:null,text:"",links:new Map(),saving:false});
        draft = scopes.get(id);
      }
    }
    turns = visible ? historyTurns : [];
    if (!desk.hidden && !loading) {
      renderSources();
      renderJournal();
    }
  }

  function edit(as) {
    if (!draft || draft.saving) return;
    if (!text.value.trim()) {
      kind.value = draft.kind = as;
      if (as === "question") draft.text = text.value = journal?.question || "";
      controls();
    } else if (kind.value !== as) {
      status(tr("保留了当前草稿，保存后再写下一条。","Save your current draft before starting another entry."));
    }
    text.focus();
  }
  function search() {
    close();
    const {assistant,files} = window.KagentChat.draftContext();
    if (assistant || files.length || chatInput.value || chatInput.readOnly ||
        document.getElementById("chat-templates-toggle").disabled) {
      chatInput.focus();
      return;
    }
    const topic = tr("检索主题","research topic");
    const value = tr("请检索「检索主题」的相关文献，列出来源和证据局限。",
      "Search the literature on research topic and list sources and limitations.");
    chatInput.value = value;
    chatInput.focus();
    chatInput.setSelectionRange(value.indexOf(topic),value.indexOf(topic)+topic.length);
    chatInput.dispatchEvent(new Event("input",{bubbles:true}));
  }
  get("form").onsubmit = async event => {
    event.preventDefault();
    if (!draft || get("save").disabled || !journal) return;
    const active = draft;
    const opened = version;
    const entry = {kind:kind.value,text:text.value.trim(),links:[...active.links.values()]};
    active.saving = true;
    controls();
    status(tr("正在保存…","Saving…"));
    try {
      const result = await invoke("append_research_entry",{...scope,expectedRevision:journal.revision,entry});
      active.kind = "interpretation";
      active.text = "";
      active.links.clear();
      if (active !== draft || desk.hidden) return;
      journal = result;
      kind.value = active.kind;
      text.value = "";
      historyPage = 1;
      renderSources();
      renderJournal();
      status(tr("已保存。","Saved."));
    } catch (error) {
      if (active === draft && !desk.hidden) status(String(error),true);
    } finally {
      active.saving = false;
      if (active === draft && !desk.hidden) {
        controls();
        if (!journal || opened !== version) void refresh();
      }
    }
  };
  toggle.onclick = () => desk.hidden ? open() : close();
  get("edit-question").onclick = () => edit("question");
  get("refresh").onclick = () => {status(); void refresh();};
  kind.onchange = () => {draft.kind = kind.value; controls();};
  text.oninput = () => {draft.kind = kind.value; draft.text = text.value; controls();};
  filter.onchange = () => {page = 1; renderSources();};
  get("more").onclick = () => {page++; renderSources();};
  get("older").onclick = () => {historyPage++; renderJournal();};
  const actions = {open,search,run:() => window.KagentExperiments.showRun(null,scope),
    compare:() => window.KagentHypotheses.open(null,scope),observe:() => edit("observation")};
  for (const button of document.querySelectorAll("[data-desk-action]")) button.onclick = actions[button.dataset.deskAction];
  for (const id of ["registered-experiments","hypothesis-plans"]) {
    document.getElementById(id).addEventListener("close",() => { if (!desk.hidden) void refresh(); });
  }
  window.addEventListener("kagent:localechange",() => {
    get("heading").textContent = desk.hidden ? tr("科研对话","Research chat") : tr("课题工作台","Research desk");
    toggle.textContent = desk.hidden ? tr("课题工作台","Research desk") : tr("返回对话","Back to chat");
    if (!desk.hidden) {renderSources(); renderJournal(); controls();}
  });
  window.KagentDesk = {update,open,close,clear};
})();
