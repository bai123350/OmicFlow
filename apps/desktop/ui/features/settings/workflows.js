"use strict";

(() => {
  const get = id => document.getElementById("wf-" + id);
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  const list = () => invoke("list_workflow_templates");
  const clone = value => structuredClone(value);
  let templates = [], experts = [];
  let draft, original, selectedStep, requestedId;
  let loading = false, writing = false, dirty = false, generation = 0;

  function status(text, error = false) {
    get("status").textContent = text;
    get("status").dataset.error = String(error);
  }
  function btn(text, action) {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = text;
    button.addEventListener("click", action);
    return button;
  }
  function section(parent, title) {
    const heading = document.createElement("h4");
    heading.textContent = title;
    parent.append(heading);
    return heading;
  }
  function stepCountText(element, count, stages) {
    const steps = `${count} ${count === 1 ? "step" : "steps"}`;
    const stageSummary = stages == null ? "" : ` · ${stages} ${stages === 1 ? "stage" : "stages"}`;
    element.dataset.en = steps + stageSummary;
    element.textContent = `${count} 步${stages == null ? "" : ` · ${stages} 个阶段`}`;
  }
  function ask(message) {
    const dialog = get("confirm");
    get("confirm-text").textContent = message;
    dialog.returnValue = "cancel";
    dialog.showModal();
    return new Promise(resolve => dialog.addEventListener("close", () => resolve(dialog.returnValue === "ok"), {once:true}));
  }
  const mayLeave = () => !dirty || ask("放弃此工作流尚未保存的修改？");
  const step = () => draft?.steps.find(item => item.id === selectedStep);
  const blankStep = () => ({id:crypto.randomUUID(), title:"新步骤", instructions:"", depends_on:[], specialist_id:null});
  const dependencyTitles = item => item.depends_on.map(id => draft.steps.find(other => other.id === id)?.title || "已移除步骤");
  function library() {
    const panel = get("library");
    const active = panel.contains(document.activeElement) ? document.activeElement.dataset.workflowId : null;
    const scroll = panel.scrollTop;
    let restore;
    panel.replaceChildren();
    for (const builtin of [true, false]) {
      const rows = templates.filter(item => item.builtin === builtin);
      if (!rows.length) continue;
      section(panel, builtin ? "内置模板" : "我的工作流");
      for (const item of rows) {
        const button = btn("", async () => {
          if (item.id !== original?.id && await mayLeave()) select(item, item);
        });
        button.dataset.workflowId = item.id;
        if (item.id === original?.id) button.setAttribute("aria-current", "true");
        const title = document.createElement("span");
        title.className = "wf-list-title";
        title.title = title.textContent = item.title;
        const count = document.createElement("small");
        count.className = "wf-list-count";
        stepCountText(count, item.steps.length);
        button.append(title, count);
        if (item.description) {
          const purpose = document.createElement("small");
          purpose.className = "wf-list-purpose";
          purpose.title = purpose.textContent = item.description;
          button.append(purpose);
        }
        panel.append(button);
        if (item.id === active) restore = button;
      }
    }
    panel.scrollTop = scroll;
    restore?.focus({preventScroll:true});
  }
  function select(item, saved, preferredStep) {
    draft = item && clone(item);
    original = saved && clone(saved);
    selectedStep = draft?.steps.find(item => item.id === preferredStep)?.id || draft?.steps[0]?.id;
    dirty = Boolean(draft && !saved);
    render();
    status("");
  }
  function graph() {
    const target = get("graph");
    target.replaceChildren();
    const complete = new Set();
    let stage = 1;
    let unresolved = false;
    while (complete.size < draft.steps.length) {
      const remaining = draft.steps.filter(item => !complete.has(item.id));
      const ready = remaining.filter(item => item.depends_on.every(id => complete.has(id)));
      const group = document.createElement("div");
      const heading = section(group, ready.length ? "阶段 " + stage : "依赖待修正");
      heading.id = "wf-stage-" + stage;
      group.setAttribute("role", "group");
      group.setAttribute("aria-labelledby", heading.id);
      const nodes = document.createElement("div");
      nodes.className = "wf-stage-steps";
      group.append(nodes);
      for (const item of ready.length ? ready : remaining) {
        const node = btn(item.title || "未命名步骤", () => {
          selectedStep = item.id;
          for (const button of target.querySelectorAll("button")) {
            button.setAttribute("aria-pressed", String(button === node));
          }
          fields();
        });
        node.dataset.stepId = item.id;
        node.setAttribute("aria-pressed", String(item.id === selectedStep));
        node.setAttribute("aria-controls", draft.builtin ? "wf-step-preview" : "wf-step");
        const deps = dependencyTitles(item);
        if (deps.length) {
          const caption = document.createElement("small");
          caption.textContent = "依赖 " + deps.join("、");
          node.append(caption);
        }
        nodes.append(node);
        complete.add(item.id);
      }
      target.append(group);
      if (!ready.length) { unresolved = true; break; }
      stage++;
    }
    stepCountText(get("overview-count"), draft.steps.length, unresolved ? null : stage - 1);
  }
  function fields() {
    const current = step();
    get("step-title").value = current.title;
    get("instructions").value = current.instructions;
    get("specialist").replaceChildren(new Option("使用当前模型", ""), ...experts.map(p => new Option(p.name,p.id)));
    if (current.specialist_id && !experts.some(expert => expert.id === current.specialist_id)) {
      get("specialist").add(new Option("原专家已不可用", current.specialist_id));
    }
    get("specialist").value = current.specialist_id || "";
    if (draft.builtin) {
      get("preview-title").textContent = current.title;
      get("preview-instructions").textContent = current.instructions;
      get("preview-expert").textContent = get("specialist").selectedOptions[0].textContent;
      const prerequisites = get("preview-deps");
      if (current.depends_on.length) {
        delete prerequisites.dataset.en;
        prerequisites.textContent = dependencyTitles(current).join("、");
      } else {
        prerequisites.dataset.en = "None";
        prerequisites.textContent = "无";
      }
    }
    const deps = get("deps");
    deps.replaceChildren();
    for (const candidate of draft.steps.filter(other => other.id !== current.id)) {
      const label = document.createElement("label");
      const check = document.createElement("input");
      check.type = "checkbox";
      check.checked = current.depends_on.includes(candidate.id);
      check.addEventListener("change", () => {
        if (check.checked) current.depends_on.push(candidate.id);
        else current.depends_on = current.depends_on.filter(id => id !== candidate.id);
        edit(); graph();
      });
      label.append(check, candidate.title || "未命名步骤");
      deps.append(label);
    }
    if (!deps.childElementCount) deps.textContent = "无其他步骤";
  }
  function controls() {
    const busy = loading || writing;
    get("new").disabled = busy;
    for (const row of get("library").querySelectorAll("button")) row.disabled = busy;
    if (!draft) return;
    const readonly = draft.builtin;
    get("config").disabled = get("step").disabled = readonly || busy;
    for (const id of ["after","add","save","remove","delete"]) get(id).hidden = readonly;
    get("delete").hidden ||= !original;
    get("after").disabled = get("add").disabled = busy || draft.steps.length >= 8;
    get("remove").disabled = busy || draft.steps.length === 1;
    get("save").disabled = busy || !dirty;
    get("use").disabled = busy || !original || dirty;
    get("copy").disabled = get("delete").disabled = busy;
  }
  function render() {
    library();
    get("detail").hidden = !draft;
    if (draft) {
      const kind = get("kind");
      if (draft.builtin) kind.dataset.en = "Built-in template · Read only";
      else delete kind.dataset.en;
      kind.textContent = draft.builtin ? "内置模板 · 只读" : original ? "自定义工作流" : "新工作流";
      get("title").value = draft.title;
      get("description").value = draft.description;
      get("config").hidden = draft.builtin;
      get("step").hidden = draft.builtin;
      get("step-preview").hidden = !draft.builtin;
      const title = get("overview-title");
      const purpose = get("overview-purpose");
      title.textContent = draft.builtin ? draft.title : "";
      purpose.textContent = draft.builtin ? draft.description : "";
      title.hidden = !title.textContent;
      purpose.hidden = !purpose.textContent;
      graph(); fields();
    }
    controls();
  }
  function edit() { dirty = true; status(""); controls(); }
  for (const [field,key] of [["title","title"],["description","description"],["step-title","title"],["instructions","instructions"]]) {
    get(field).addEventListener("input", event => {
      (field === "title" || field === "description" ? draft : step())[key] = event.target.value;
      edit();
      if (field === "step-title") graph();
    });
  }
  get("specialist").addEventListener("change", () => { step().specialist_id = get("specialist").value || null; edit(); });
  for (const id of ["add","after"]) get(id).addEventListener("click", () => {
    const addition = blankStep();
    if (id === "after") addition.depends_on.push(selectedStep);
    draft.steps.push(addition);
    selectedStep = addition.id;
    edit(); render(); get("step-title").focus();
  });
  get("remove").addEventListener("click", () => {
    draft.steps = draft.steps.filter(item => item.id !== selectedStep);
    for (const item of draft.steps) item.depends_on = item.depends_on.filter(id => id !== selectedStep);
    selectedStep = draft.steps[0].id; edit(); render();
    get("graph").querySelector('[aria-pressed="true"]')?.focus();
  });
  get("copy").addEventListener("click", () => {
    select({...draft,id:crypto.randomUUID(),title:draft.title + " 副本",builtin:false}, null, selectedStep);
    get("title").focus();
  });
  get("new").addEventListener("click", async () => {
    if (!await mayLeave()) return;
    select({id:crypto.randomUUID(),title:"",description:"",steps:[blankStep()],builtin:false}, null);
    get("title").focus();
  });
  async function mutate(remove) {
    if (writing || !draft || draft.builtin) return;
    if (remove && !await ask("删除工作流「" + original.title + "」？")) return;
    writing = true; controls();
    try {
      if (remove) {
        await invoke("delete_workflow_template",{id:original.id,previous:original});
        templates = templates.filter(item => item.id !== original.id);
        select(templates[0],templates[0]);
        status("工作流已删除。");
      } else {
        const saved = await invoke("save_workflow_template",{template:draft, previous:original || null});
        templates = [...templates.filter(item => item.id !== saved.id),saved];
        select(saved,saved,selectedStep);
        status("工作流已保存。");
      }
    } catch (error) { status(String(error),true); get("retry").hidden = false; }
    finally { writing = false; controls(); }
  }
  get("delete").addEventListener("click", () => mutate(true));
  get("save").addEventListener("click", () => mutate(false));

  async function load(id) {
    const ticket = ++generation;
    loading = true; controls(); status("正在读取工作流…"); get("retry").hidden = true;
    try {
      const [items,profiles] = await Promise.all([list(),invoke("list_specialists")]);
      if (ticket !== generation) return;
      templates = items; experts = profiles;
      const selected = items.find(item => item.id === (id || original?.id)) || (!id && items[0]);
      select(selected,selected);
      if (!selected && id) status("找不到绑定的工作流。",true);
    } catch (error) {
      if (ticket !== generation) return;
      select(null,null); status(String(error),true); get("retry").hidden = false;
    } finally { if (ticket === generation) { loading = false; controls(); } }
  }
  async function prepare(id, text = "") {
    const session = window.KagentChat.sessionId;
    const route = location.href;
    const project = history.state?.project?.path;
    const item = (await list()).find(template => template.id === id);
    if (!item) throw Error("绑定的工作流已删除，请重新选择。");
    if (project !== history.state?.project?.path || session !== window.KagentChat.sessionId || route !== location.href) {
      throw Error("当前项目或会话已切换，请重新选择工作流。");
    }
    const settings = document.getElementById("workspace-settings");
    if (document.body.dataset.view !== "workspace") window.KagentNavigation.openWorkspace();
    window.KagentChat.attachAssistant({kind:"workflow",id,title:item.title},text);
    if (settings.open) settings.close();
    document.getElementById("chat-question").focus();
  }
  get("use").addEventListener("click", () => prepare(original.id).catch(error => status(String(error),true)));
  function open(id) {
    requestedId = id;
    window.KagentSettings.open("workflows");
  }
  document.addEventListener("kagent:settings-tab", async event => {
    if (event.detail !== "workflows" || writing) return;
    const id = requestedId; requestedId = undefined;
    if (dirty && (!id || !await mayLeave())) return;
    load(id);
  });
  get("retry").addEventListener("click", async () => {
    if (await mayLeave()) load(original?.id);
  });
  document.getElementById("choose-workflow").addEventListener("click", () => open());
  window.OmicFlowWorkflowHistory({invoke,async create(template,current){
    if (writing || loading || !await mayLeave() || !current()) return false;
    select(template,null);
    get("title").focus();
    return true;
  }});
  window.KagentWorkflows = {list,prepare,open,clear:() => window.KagentChat.clearAssistant()};
})();
