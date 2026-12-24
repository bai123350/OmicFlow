module.exports = async function checkResearchSidebarLayout() {
  const get = id => document.getElementById(id);
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const wait = async (fn, message) => {
    for (let i = 0; i < 120; i++) {
      if (fn()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(message);
  };
  const project = {name:"城市观测", path:"C:\\Research\\UrbanStudy"};
  const title = "留出站点的预测误差";
  const filename = "observations-" + "long".repeat(20) + ".csv";
  const invoke = window.__TAURI__.core.invoke;
  let loaded = 0;
  let stepCounts = {total:2,finished:1};
  window.__TAURI__.core.invoke = async (cmd, args) => {
    if (cmd === "get_project_context") return {session_id:args.sessionId, session_revision:null, revision:0, source:null};
    if (cmd === "workspace_research_overview") {
      loaded = args.sessionId;
      const populated = loaded === 2;
      return {tasks:populated ? [{id:"holdout",title,kind:"plan",state:"running",...stepCounts,hosts:[],evidence_count:0}] : [],
        artifacts:populated ? [{id:"result",kind:"report",title:filename,path:project.path+"\\"+filename,available:true}] : [],
        truncated:false};
    }
    if (cmd === "research_plan") return {task_id:"holdout",topic:title,project:project.path,phase:"运行中",
      control:{revision:0,state:"active",events:[]},steps:[{ordinal:1,kind:"metrics",state:"running",dependencies:[]}],
      provenance:[],comparisons:[],report:null,source_urls:[]};
    return invoke(cmd, args);
  };
  function open() {
    if (get("workspace-tools").hidden) get("app-tools-toggle").click();
    if (get("research-pane").hidden) get("tools-tab-research").click();
  }
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await wait(() => window.KagentChat.sessionId === 1, "the research project has an active conversation");
    open();
    const pane = get("research-pane");
    const entry = get("open-registered-experiments");
    const tools = get("open-professional");
    const compare = get("open-hypothesis-plans");
    const context = get("research-context");
    const groups = ["progress", "evidence", "artifacts"].map(name => get("research-" + name));
    await wait(() => loaded === 1 && groups.every(section => !section.open), "empty sections start collapsed");
    const group = groups[0].parentElement;
    check(group !== pane && groups.every(section => section.parentElement === group),
      "progress, evidence and outputs form a single group");
    check(entry.checkVisibility() && context.open && !get("research-context-instructions").open &&
      entry.getBoundingClientRect().bottom <= context.getBoundingClientRect().top + 1 &&
      context.getBoundingClientRect().bottom <= group.getBoundingClientRect().top + 1,
      "the experiment launcher precedes the visible context card and the operations group");
    const icons = [tools,entry,compare,context.querySelector("summary"),...groups.map(section => section.querySelector("summary"))];
    await wait(() => icons.every(item => item.querySelector("use")?.getBBox().width > 0), "all sidebar icons load from the sprite");
    const checkWidth = () => {
      check(pane.scrollWidth <= pane.clientWidth + 1 && document.documentElement.scrollWidth <= innerWidth + 1,
        "the research panel and window fit horizontally");
      const box = pane.getBoundingClientRect();
      for (const item of [tools, entry, compare, context, ...groups]) {
        const rect = item.getBoundingClientRect();
        check(rect.left >= box.left - 1 && rect.right <= box.right + 1, "each sidebar section fits the pane");
      }
      const left = entry.getBoundingClientRect(), right = compare.getBoundingClientRect();
      const top = tools.getBoundingClientRect();
      check(tools.checkVisibility() && top.bottom <= left.top && Math.abs(top.width-(right.right-left.left))<=1,
        "the research tools launcher spans both actions without displacing either of them");
      check(Math.abs(left.top-right.top) <= 1 && Math.abs(left.width-right.width) <= 1 && left.right <= right.left,
        "the two research actions have equal width and share one row");
      for (const launcher of [entry,compare]) {
        const icon = launcher.querySelector("svg").getBoundingClientRect(), label = launcher.querySelector("span[data-en]").getBoundingClientRect();
        check(icon.bottom <= label.top + 1 && icon.width > 0 && label.width > 0,"both action icons and their labels are visible and vertically ordered");
      }
    };
    const checkThemes = () => {
      for (const theme of ["dark", "light"]) {
        window.dispatchEvent(new CustomEvent("kagent:theme", {detail:theme}));
        check(document.documentElement.dataset.theme === theme, "the requested application theme is active");
        checkWidth();
      }
    };
    const separator = get("tools-resize");
    if (!separator.hidden) {
      separator.dispatchEvent(new KeyboardEvent("keydown", {key:"Home",bubbles:true,cancelable:true}));
      check(separator.getAttribute("aria-valuenow") === separator.getAttribute("aria-valuemin"),
        "the docked layout is tested at its smallest adjustable width");
    }
    checkThemes();
    const heading = groups[1].querySelector("summary");
    heading.click();
    check(groups[1].open && groups[1].innerText.trim() !== heading.innerText.trim(),
      "users can expand an empty section to read its explanation");
    heading.click();
    await window.KagentChat.selectSession(null, 1);
    open();
    await wait(() => loaded === 2 && groups[0].open && groups[2].open &&
      groups[0].innerText.includes(title) && groups[2].innerText.includes(filename),
      "recorded tasks and outputs open and display their actual data");
    const bar = groups[0].querySelector("progress");
    check(bar?.value === 1 && bar.max === 2 && bar.checkVisibility(), "the progress bar reflects one of two measured steps");
    checkThemes();
    stepCounts = {};
    groups[0].querySelector('[data-research-focus="refresh"]').click();
    await wait(() => !groups[0].querySelector("progress") && get("research-task-select")?.value === "holdout",
      "a task with no reported step counts shows no progress bar");
    await fetch("/report", {method:"POST",body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST",body:String(error.stack || error)});
  }
};
