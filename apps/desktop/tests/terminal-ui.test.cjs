// Run with Node 20+ and the project test browser.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const http = require("node:http");
const {spawn} = require("node:child_process");
const {test} = require("node:test");
const {resolveTestBrowser} = require("./test-browser.cjs");

function mockTransport(deferExtensionPreferences) {
  const firstRun = !sessionStorage.getItem("fixture.seeded");
  const reopened = Boolean(sessionStorage.getItem("fixture.testReopen"));
  window.previousSample = Date.now() - 90_000;
  if (!firstRun && !sessionStorage.getItem("fixture.testReopen")) {
    // Start the upgrade fixture with legacy WebView settings and no native host list.
    sessionStorage.removeItem("fixture.fleet");
    localStorage.setItem("kagent.terminals.hosts.v1", JSON.stringify([
      {host: "node-a", helper: "/opt/kagent/probe.py"}, {host: "node-b"},
      {kind: "local", host: "本机"}, {kind: "local", host: "本机"},
    ]));
    for (const host of ["node-b", "本机"]) {
      localStorage.setItem("kagent.monitor.times.v1:" + host, JSON.stringify({last: window.previousSample, gap: null}));
    }
  }
  window.requests = [];
  window.resourceCalls = [];
  window.released = [];
  window.turns = firstRun ? [] : [{user: "已保存的问题", answer: "已保存的回复", mode: "local", evidence: []}];
  if (reopened) window.turns = JSON.parse(sessionStorage.getItem("fixture.literatureTurns"));
  const sessions = new Map([[1, window.turns]]);
  let activeSession = 1;
  window.extensionQueries = [];
  window.extensionPreferenceReads = [];
  if (deferExtensionPreferences) localStorage.setItem("kagent.preferences.extensionAutoRefresh", "off");
  window.sessionSelections = [];
  window.extensions = {
    skills:["paper-review"], mcp:["lab-index"], skills_error:null, mcp_error:null,
    skill_details:[{name:"paper-review", description:"项目论文审读 <em data-skill-fixture>来源说明</em>", issue:null}],
  };
  const builtinSkills = [
    {name:"paper-close-reading",title:"论文精读",command:"论文精读",description:"定位关键论据。"},
    {name:"paper-methods-review",title:"方法审读",command:"方法审读",description:"审读研究方法。"},
    {name:"paper-comparison",title:"论文对读",command:"论文对读",description:"逐项核对两篇材料。"},
    {name:"paper-screening",title:"论文筛选",command:"论文筛选",description:"核对筛选标准与论文材料。"},
    {name:"literature-evidence",title:"文献证据综述",command:"",description:"根据已查到的证据组织综述。"},
    {name:"search-strategy",title:"文献检索策略",command:"",description:"设计可复现的检索条件。"}
  ];
  const builtinSources = [
    ["crossref","Crossref"], ["open-library","Open Library"], ["arxiv","arXiv"], ["openalex","OpenAlex"],
    ["datacite","DataCite"], ["zenodo","Zenodo"], ["figshare","Figshare"], ["dryad","Dryad"], ["geo","NCBI GEO"],
    ["doaj","DOAJ"], ["nasa-ntrs","NASA NTRS"], ["loc-archives","Library of Congress"],
  ].map(([id,title]) => ({id,title,description:title + " 科研目录"}));
  const extensionPreferences = {
    enabled:JSON.parse(sessionStorage.getItem("fixture.extensionPreferences")) ??
      Object.fromEntries(["pubmed",...builtinSkills.map(skill => skill.name),...builtinSources.map(source => source.id)].map(id => [id,true])),
    builtin_skills:builtinSkills, builtin_sources:builtinSources, pubmed_url:"https://pubmed.mcp.claude.com/mcp",
  };
  window.chatRequests = [];
  window.openedDois = [];
  window.openedPmids = [];
  window.jobChecks = [];
  window.replayReads = [];
  window.evidenceChecks = [];
  window.clearCount = 0;
  window.historyError = firstRun || reopened ? "" : "记录文件损坏";
  const modelOptions = [
    {provider:"local", model:null, label:"本地模式"},
    {provider:"deepseek", model:"deepseek-chat", label:"DeepSeek Chat"},
    {provider:"anthropic", model:"claude-sonnet-fixture", label:"Claude Sonnet " + "long-model-id-".repeat(6)},
  ];
  const savedKeys = new Set();
  const providers = [
    {id:"deepseek", label:"DeepSeek", key_env:"DEEPSEEK_API_KEY", has_key:true, base_url:"https://api.deepseek.com", custom_endpoint:false},
    {id:"anthropic", label:"Anthropic", key_env:"ANTHROPIC_API_KEY", has_key:true, base_url:"https://api.anthropic.com/v1", custom_endpoint:false},
    {id:"openai", label:"OpenAI", key_env:"OPENAI_API_KEY", has_key:false, base_url:"https://api.openai.com/v1", custom_endpoint:false},
    {id:"custom", label:"自定义兼容服务", key_env:"KAGENT_CUSTOM_API_KEY", has_key:false, base_url:null, custom_endpoint:true},
  ];
  window.addedModels = [];
  window.modelReads = [];
  window.modelWrites = [];
  let directoryFetched = false;
  let directoryNotices = [];
  let selectedModel = JSON.parse(sessionStorage.getItem("fixture.savedModel")) ||
    (firstRun ? {provider:"local", model:null} : {provider:"deepseek", model:"deepseek-chat"});
  const projects = JSON.parse(sessionStorage.getItem("fixture.projects") || "[]");
  window.projectCalls = [];
  const transcripts = new Map();
  window.setLocalConsoleEntry = (projectPath, entry) => {
    const entries = transcripts.get(projectPath) || [];
    const index = entries.findIndex(previous => previous.id === entry.id);
    if (index === -1) entries.push(entry);
    else entries[index] = entry;
    transcripts.set(projectPath, entries);
  };
  window.shellCalls = [];
  const defaultPreferences = {
    agent:{max_iterations:10, max_search_pages:null, max_context_sources:null},
    literature:{rows:5, sort:"relevance", work_type:"all", from_year:null, to_year:null},
    report:{format:"markdown", include_questions:true, include_evidence:true},
  };
  const preferences = structuredClone(defaultPreferences);
  // A setting saved before the factory default changed remains the active budget.
  if (firstRun) preferences.agent = {max_iterations:6};
  const projectBudgets = new Map(JSON.parse(sessionStorage.getItem("fixture.projectBudgets") || "[]"));
  window.researchCalls = [];
  const eventHandlers = new Map();
  window.emitAgentProgress = payload => eventHandlers.get("agent-run-progress")?.({payload});
  window.emitDatabaseSearches = payload => eventHandlers.get("agent-run-database-searches")?.({payload});
  window.emitAgentControl = payload => eventHandlers.get("agent-run-control")?.({payload});
  window.stopRequests = [];
  window.emitAgentTrace = payload => eventHandlers.get("agent-run-trace")?.({payload});
  let maximized = false;
  window.windowActions = [];
  const mainWindow = {
    async isMaximized() { return maximized; },
    async minimize() { window.windowActions.push("minimize"); },
    async toggleMaximize() {
      maximized = !maximized;
      window.windowActions.push("toggleMaximize");
    },
    async close() { window.windowActions.push("close"); },
  };
  window.__TAURI__ = {window:{getCurrentWindow:() => mainWindow}, event: {async listen(name, callback) {
    eventHandlers.set(name, callback);
    return () => eventHandlers.delete(name);
  }}, core: {invoke(name, args) {
    if (name === "load_fleet_hosts") {
      if (sessionStorage.getItem("fixture.verifyToolsMemoryReload")) {
        if (!window.fleetLoadFailed) {
          window.fleetLoadFailed = true;
          return Promise.reject("Transient database failure");
        }
        return new Promise(resolve => {
          window.finishFleetRestore = () => resolve(JSON.parse(sessionStorage.getItem("fixture.fleet")));
        });
      }
      const saved = JSON.parse(sessionStorage.getItem("fixture.fleet"));
      const hosts = (saved ?? args.legacy).map(item => ({...item, generation:item.generation || crypto.randomUUID()}));
      if (hosts.length) sessionStorage.setItem("fixture.fleet", JSON.stringify(hosts));
      return Promise.resolve(hosts);
    }
    if (name === "update_fleet_host") {
      const saved = JSON.parse(sessionStorage.getItem("fixture.fleet") || "[]");
      const index = saved.findIndex(item => item.host === args.host);
      let generation = null;
      if (args.helper === null) {
        if (!args.expectedGeneration) return Promise.reject("Missing host registration");
        if (index < 0) return Promise.resolve(null);
        if (saved[index].generation !== args.expectedGeneration) return Promise.reject("Host registration changed");
        saved.splice(index, 1);
      } else {
        if (index >= 0) return Promise.reject("Host already registered");
        generation = crypto.randomUUID();
        saved.push({host:args.host, helper:args.helper, generation});
      }
      sessionStorage.setItem("fixture.fleet", JSON.stringify(saved));
      return Promise.resolve(generation);
    }
    if (name === "quick_action_list" || name === "quick_action_save") {
      const saved = JSON.parse(sessionStorage.getItem("fixture.quickActions") || "null") ??
        [{id:"research-literature", label:"调研文献", enabled:true, workflow_id:null}];
      if (name === "quick_action_list") return Promise.resolve(saved);
      if (JSON.stringify(saved) !== JSON.stringify(args.previous)) return Promise.reject("快捷动作已变更");
      sessionStorage.setItem("fixture.quickActions", JSON.stringify(args.actions));
      return Promise.resolve(structuredClone(args.actions));
    }
    if (name === "detect_local_environment") return Promise.resolve({
      powershell:"C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe", ssh:null,
    });
    if (["get_project_agent_settings", "save_project_agent_settings", "reset_project_agent_settings"].includes(name)) {
      if (!args?.projectPath) return Promise.reject("需要项目目录");
      if (name !== "get_project_agent_settings") {
        if (name === "save_project_agent_settings") projectBudgets.set(args.projectPath, {...args.settings});
        else projectBudgets.delete(args.projectPath);
        window.researchCalls.push({name, ...args});
        sessionStorage.setItem("fixture.projectBudgets", JSON.stringify([...projectBudgets]));
      }
      return Promise.resolve({
        ...(projectBudgets.get(args.projectPath) ?? preferences.agent),
        default_max_iterations:defaultPreferences.agent.max_iterations,
        project_override:projectBudgets.has(args.projectPath),
      });
    }
    if (name === "reset_research_settings") {
      preferences[args.section] = {...defaultPreferences[args.section]};
      return Promise.resolve();
    }
    for (const section of Object.keys(preferences)) {
      const meta = section === "agent" ? {default_max_iterations:defaultPreferences.agent.max_iterations} : {};
      if (name === "get_" + section + "_settings") return Promise.resolve({...preferences[section], ...meta});
      if (name === "save_" + section + "_settings") {
        window.researchCalls.push({name, ...args});
        preferences[section] = {...args.settings};
        return Promise.resolve({...preferences[section], ...meta});
      }
    }
    if (name === "export_session_report") {
      window.researchCalls.push({name, ...args});
      return Promise.resolve({turns:window.turns.length, path:args.projectPath + "/会话.txt"});
    }
    if (name === "project_named_memories") {
      window.researchCalls.push({name,...args});
      return Promise.resolve({preference:null, memories:[{name:"采样策略",value:"使用基线 A",version:2,updated_at_unix:1750000000}]});
    }
    if (name === "project_forget_named_memory") {
      window.researchCalls.push({name,...args});
      return Promise.resolve();
    }
    if (name === "read_extension_preferences") {
      const snapshot = () => structuredClone(extensionPreferences);
      if (!deferExtensionPreferences) return Promise.resolve(snapshot());
      return new Promise((resolve, reject) => window.extensionPreferenceReads.push({
        resolve: () => resolve(snapshot()), reject,
      }));
    }
    if (name === "set_extension_enabled" || name === "set_extensions_enabled") {
      return Promise.resolve().then(() => window.extensionWrite?.()).then(() => {
        for (const id of args.ids ?? [args.id]) extensionPreferences.enabled[id] = args.enabled;
        sessionStorage.setItem("fixture.extensionPreferences", JSON.stringify(extensionPreferences.enabled));
        return structuredClone(extensionPreferences);
      });
    }
    if (name === "project_extensions") {
      window.extensionQueries.push(args.projectPath);
      const result = window.extensionRead ? window.extensionRead(args.projectPath) : Promise.resolve(window.extensions);
      return result.then(project => ({...project, builtin_skills:builtinSkills, pubmed_url:extensionPreferences.pubmed_url}));
    }
    if (name === "chat_sessions") {
      sessions.set(activeSession, window.turns);
      return Promise.resolve([...sessions].map(([id, turns]) => ({
        id, title:turns[0]?.user || "新会话", active:id === activeSession,
      })));
    }
    if (name === "chat_select_session") {
      window.sessionSelections.push(args);
      if (args.expectedId !== activeSession) return Promise.reject("会话已切换");
      sessions.set(activeSession, window.turns);
      if (args.id === null) {
        activeSession = Math.max(...sessions.keys()) + 1;
        sessions.set(activeSession, []);
      } else if (sessions.has(args.id)) {
        activeSession = args.id;
      } else {
        return Promise.reject("会话不存在");
      }
      window.turns = sessions.get(activeSession);
      return Promise.resolve(activeSession);
    }
    if (name === "local_console_snapshot") return Promise.resolve(transcripts.get(args.projectPath) || []);
    if (name === "local_console_run") {
      window.shellCalls.push(args);
      const entries = transcripts.get(args.projectPath) || [];
      const directory = args.projectPath ?? "C:\\work";
      entries.push({id:entries.length + 1, source:"powershell", state:"succeeded",
        command:args.action === "list" ? "Get-ChildItem" : "Get-Location",
        output:args.action === "list" ? "<em>论文.pdf</em>" : directory});
      transcripts.set(args.projectPath, entries);
      return Promise.resolve();
    }
    if (name === "project_list") return Promise.resolve([...projects]);
    if (name === "select_project_folder") return Promise.resolve(window.chosenFolder ?? null);
    if (name === "project_create" || name === "project_open") {
      window.projectCalls.push({name, ...args});
      if (window.projectFailure) return Promise.reject(window.projectFailure);
      const path = name === "project_create" ? args.parent + "\\" + args.name : args.path;
      const project = {name:path.split("\\").pop(), path};
      const index = projects.findIndex(item => item.path === path);
      if (index >= 0) projects.splice(index, 1);
      projects.unshift(project);
      sessionStorage.setItem("fixture.projects", JSON.stringify(projects));
      return Promise.resolve(project);
    }
    if (name === "open_pubmed_record") {
      window.openedPmids.push(args.pmid);
      return Promise.resolve();
    }
    if (name === "open_preferred_research_source" && args.automatic) return Promise.resolve(false);
    if (name === "read_literature_summary") return Promise.resolve(null);
    if (name === "open_literature_doi") {
      window.openedDois.push(args.doi);
      return window.openDoiError ? Promise.reject(window.openDoiError) : Promise.resolve();
    }
    if (name === "chat_model_catalog") {
      window.modelReads.push(args.refresh);
      if (args.refresh) {
        if (window.discoveryFailure) return Promise.reject(window.discoveryFailure);
        directoryFetched = true;
        directoryNotices = window.discoveryNotices || [];
      }
      const options = modelOptions.filter(m => directoryFetched || m.provider === "local" || m.provider === selectedModel.provider);
      const catalog = {selected:selectedModel, options, saved_profiles:[...window.addedModels], notices:directoryNotices, providers:providers.map(p => ({...p, has_key:p.has_key || savedKeys.has(p.id)}))};
      if (window.delaySettingsCatalog && !args.refresh) {
        window.delaySettingsCatalog = false;
        return new Promise(resolve => { window.resumeSettingsCatalog = () => resolve(catalog); });
      }
      if (!firstRun && !args.refresh && !sessionStorage.getItem("fixture.testReopen")) {
        return new Promise(resolve => { window.finishInitialCatalog = () => resolve(catalog); });
      }
      if (window.holdRefresh && args.refresh) {
        window.holdRefresh = false;
        return new Promise(resolve => { window.finishRefresh = () => resolve(catalog); });
      }
      return Promise.resolve(catalog);
    }
    if (name === "model_key_status" || name === "model_save_key" || name === "model_remove_key") {
      const target = args.baseUrl ? args.provider + "/" + args.baseUrl : args.provider;
      const supported = args.provider !== "local" && (args.provider !== "custom" || Boolean(args.baseUrl));
      if (name === "model_key_status") return Promise.resolve({supported, stored:savedKeys.has(target)});
      if (!supported) return Promise.reject("需要服务地址");
      if (name === "model_save_key") savedKeys.add(target); else savedKeys.delete(target);
      return Promise.resolve();
    }
    if (name === "chat_add_model") {
      if (args.previous) {
        const prior = window.addedModels.findIndex(profile => JSON.stringify(profile) === JSON.stringify(args.previous));
        if (prior < 0) return Promise.reject("模型配置已变化");
        window.addedModels.splice(prior, 1);
      }
      selectedModel = {...args.selection};
      window.addedModels.push(selectedModel);
      modelOptions.push({...selectedModel, label:selectedModel.model});
      sessionStorage.setItem("fixture.savedModel", JSON.stringify(selectedModel));
      return Promise.resolve(selectedModel);
    }
    if (name === "chat_set_model") return new Promise((resolve, reject) => {
      window.modelWrites.push({selection:args.selection, reject, save() {
        selectedModel = args.selection;
        sessionStorage.setItem("fixture.savedModel", JSON.stringify(selectedModel));
        resolve(selectedModel);
      }});
    });
    if (name === "chat_history") return window.historyError
      ? Promise.reject(window.historyError) : Promise.resolve([...window.turns]);
    if (name === "chat_clear") { window.turns = []; window.clearCount++; return Promise.resolve(); }
    if (name === "stop_automatic_research") return new Promise((resolve, reject) => {
      window.stopRequests.push({requestId:args.requestId, resolve, reject});
    });
    if (name === "chat_send") return new Promise((resolve, reject) => window.chatRequests.push({
      ...args, reject,
      complete(turn) { window.turns.push(turn); resolve(turn); },
    }));
    if (name === "chat_jobs") return new Promise((resolve, reject) => window.jobChecks.push({resolve, reject}));
    if (name === "research_experiment_family") return null;
    if (name === "claim_check_history") return [];
    if (["list_task_runs","task_replay","research_plan","answer_research_question","select_research_model","control_research_plan","export_research_report"].includes(name)) {
      return new Promise((resolve, reject) => window.replayReads.push({name, ...args, resolve, reject}));
    }
    if (name === "chat_job_evidence") return new Promise((resolve, reject) => window.evidenceChecks.push({...args, resolve, reject}));
    if (name === "unwatch_resources") { window.released.push(args.id); return Promise.resolve(); }
    if (name === "terminal_snapshot") {
      return new Promise((resolve, reject) => window.requests.push({...args, resolve, reject}));
    }
    if (name === "watch_local_resources" || name === "watch_resources" || name === "resource_snapshot") {
      return new Promise((resolve, reject) => window.resourceCalls.push({name, ...args, resolve, reject}));
    }
    throw Error(name);
  }}};
}

async function projectDocument() {
  const frame = document.querySelector("#project-page");
  const deadline = Date.now() + 3000;
  do {
    const page = frame?.contentDocument;
    if (page?.location.pathname === "/projects.html" &&
        page.getElementById("project-list")?.getAttribute("aria-busy") === "false") return page;
    await new Promise(resolve => setTimeout(resolve, 10));
  } while (Date.now() < deadline);
  throw Error("Standalone projects.html did not load its recent folders");
}

function checkWorkspace(stage) {
  const bounds = selector => document.querySelector(selector).getBoundingClientRect();
  const dock = bounds("#chat-dock");
  const tools = bounds("#workspace-tools");
  const input = bounds("#chat-question");
  const commandBar = bounds("#app-command-bar");
  const help = bounds("#app-menu-help");
  const caption = bounds("#app-window-controls");
  if (help.right > caption.left || caption.height <= 0 || caption.bottom > commandBar.bottom + 1) {
    throw new Error(`${stage}: window controls and app menus should share one row without overlapping`);
  }
  const local = bounds("#local-node summary");
  const attention = bounds("#attention");
  if (attention.top < local.bottom && attention.bottom > local.top &&
      attention.right > local.left && attention.left < local.right) {
    throw new Error(`${stage}: remote status count overlaps the local node control`);
  }
  if (document.querySelector("#chat-dock").inert) {
    if (tools.width < innerWidth - 1 || tools.top < commandBar.bottom - 1 || tools.bottom > innerHeight + 1) {
      throw new Error(`${stage}: full-width tools should stay below the titlebar and inside the viewport`);
    }
    return;
  }
  if (dock.height < innerHeight * .6 - 1 || Math.abs(dock.bottom - innerHeight) > 1 ||
      (tools.width && tools.left < dock.right - 1) || input.bottom > dock.bottom + 1 || input.top < dock.top ||
      bounds("#chat-log").height <= 0) {
    throw new Error(`${stage}: chat ${dock.width}×${dock.height}px in ${innerWidth}×${innerHeight}px, tools start at ${tools.left}, composer ends at ${input.bottom}`);
  }
}

function openTerminalTools() {
  const get = id => document.getElementById(id);
  if (get("workspace-tools").hidden) get("app-tools-toggle").click();
  if (get("fleet-workspace").hidden) get("tools-tab-terminals").click();
}

async function exercise() {
  function check(condition, message) { if (!condition) throw Error(message); }
  const panel = host => document.querySelector(`.host-panel[aria-label="${host}"]`);
  const next = host => {
    const index = window.requests.findIndex(q => q.host === host);
    check(index >= 0, "No snapshot request for " + host);
    return window.requests.splice(index, 1)[0];
  };
  const job = (id, screen) => ({operation_id: id, session: "kagent-" + id, workdir: "/work", command: "echo ok", screen});
  const takeResource = (name, key) => {
    const index = window.resourceCalls.findIndex(q => q.name === name && (q.host ?? q.id) === key);
    check(index >= 0, "No " + name + " request for " + key);
    return window.resourceCalls.splice(index, 1)[0];
  };
  const sample = {
    status: "ok", last_success_ms: Date.now(), stale: false, consecutive_failures: 0, error: null,
    resources: {cpu_percent: 0, memory_total_bytes: 16 * 2 ** 30, memory_available_bytes: 3.5 * 2 ** 30, load_one: null},
  };
  const restart = () => {
    history.replaceState(null, "", location.pathname + location.search);
    location.reload();
  };
  try {
    if (!sessionStorage.getItem("fixture.seeded")) {
      await checkProjectHome();
      await checkFirstRun();
      await checkSidebar();
      await checkResearchSettings();
      await checkSoftwareUpdates();
      sessionStorage.setItem("fixture.seeded", "true");
      restart();
      return;
    }
    const home = await projectDocument();
    check(document.body.dataset.view === "home" && home.querySelector("#project-list .project-row"),
      "the next launch starts on the project home with its saved folders");
    check(!document.getElementById("extensions-auto").checked && !window.extensionQueries.length,
      "reopen retains the opt-out and performs no extension reads on the project home");
    home.getElementById("home-settings").click();
    document.querySelector('[data-settings-tab="skills"]').click();
    await new Promise(resolve => setTimeout(resolve, 0));
    check(!document.getElementById("extension-paper-methods-review").checked &&
      document.getElementById("extension-paper-comparison").checked, "reopen restores individual global skill preferences on home");
    document.getElementById("settings-back").click();
    home.querySelector("#workspace-tab").click();
    if (sessionStorage.getItem("fixture.testReopen")) {
      await new Promise(resolve => setTimeout(resolve, 0));
      check(window.resourceCalls.filter(q => q.name === "watch_local_resources").length === 1 &&
        document.querySelector("#local-node") && !panel("本机") && !document.querySelector("#panels .host-panel"),
        "a malformed remote configuration still starts a single local research node");
      check(window.modelReads.includes(false) && !window.modelReads.includes(true) &&
        /claude/i.test(document.querySelector("#chat-model-toggle").textContent),
        "reopen restores the saved provider and model without contacting the providers");
      const links = document.querySelectorAll(".chat-turn .doi-source");
      const receipts = [...document.querySelectorAll("details.agent-run-receipt")].map(row => row.textContent);
      check(links.length === 2 && !window.openedDois.length &&
        receipts.some(text => text.includes("Crossref") && text.includes("已达到检索范围上限")) &&
        receipts.some(text => text.includes("PubMed MCP") && text.includes("未找到匹配资料")) &&
        receipts.every(text => !/模型决策\s*\d|工具调用\s*\d|检索请求\s*\d|每轮上下文/.test(text)),
        "reopen restores named tool outcomes and confirmed sources without the former counters");
      const reopened = [...document.querySelectorAll(".chat-turn")];
      const continuation = reopened.find(row => row.querySelector(".chat-user").textContent === "继续");
      const savedTrace = continuation?.querySelector("details.agent-run-receipt");
      check(savedTrace?.hasAttribute("data-discussion") && !savedTrace.open && savedTrace.querySelector(".agent-trace-time")?.textContent &&
        savedTrace.querySelector("details.agent-trace-step")?.textContent.includes("已生成方向说明"),
        "the ordinary continuation keeps its actual model output and duration after reopening");
      check(reopened.some(row => row.querySelector("details.agent-run-receipt pre") &&
        row.textContent.includes("图文献记录 <em>原文</em>")), "reopen restores the actual multiline tool transcript");
      links[0].click();
      await Promise.resolve();
      check(window.openedDois[0] === "10.1234.5/graphs/a#1", "reopened source resolves to the original DOI");
      await checkReopenedPubmedRetry();
      await checkResearchAnswerLayout();
      await checkModelSettings();
      const pending = takeResource("watch_local_resources");
      window.dispatchEvent(new PageTransitionEvent("pagehide", {persisted:false}));
      pending.resolve(32);
      await Promise.resolve();
      check(window.released.includes(32), "closing during initial local registration releases the late subscription");
      await fetch("/report", {method: "POST", body: "ok"});
      return;
    }
    const a = panel("node-a");
    const b = panel("node-b");
    const local = document.querySelector("#local-node");
    checkWorkspace("empty conversation with restored hosts");
    const toolsToggle = document.querySelector("#app-tools-toggle");
    const tools = document.querySelector("#workspace-tools");
    const hostPicker = document.querySelector("#tools-host");
    const overview = document.querySelector("#terminal-overview");
    const chooseHost = host => {
      hostPicker.value = host;
      hostPicker.dispatchEvent(new Event("change", {bubbles:true}));
    };
    const showing = card => card.getClientRects().length > 0;
    const workstation = document.querySelector("#local-terminal");
    const collapsedWidth = document.querySelector("#chat-log").clientWidth;
    check(tools.hidden && toolsToggle.getAttribute("aria-expanded") === "false",
      "the workspace starts on the conversation with the tools closed");
    check(!window.requests.length, "restoring hosts with terminals closed makes no SSH snapshot requests");
    openTerminalTools();
    check(!tools.hidden && toolsToggle.getAttribute("aria-expanded") === "true" &&
      showing(workstation) && !showing(a) && !showing(b), "the Terminals tab initially shows the local terminal alone");
    checkWorkspace("terminals open");
    check(!window.requests.length, "the local terminal makes no remote snapshot requests");
    toolsToggle.click();
    check(tools.hidden && document.querySelector("#chat-log").clientWidth === collapsedWidth,
      "closing tools restores the conversation width");
    openTerminalTools();
    overview.click();
    check([workstation, a, b].every(showing), "overview exposes the local and both remote terminals");
    check(workstation === document.querySelector("#panels").firstElementChild &&
      workstation.querySelector("#local-output"), "local command output is pinned before remote terminals");
    check(!panel("本机") && window.resourceCalls.filter(q => q.name === "watch_local_resources").length === 1 &&
      !local.querySelector(".remove") && document.querySelector("#total").textContent === "2",
      "old duplicate opt-in records produce one pinned local node, distinct from the two SSH servers");
    for (const restored of [local, b]) {
      check(restored.querySelector(".resource-gap").textContent.includes("等待新样本") &&
        restored.querySelector(".resource-stamp time").textContent !== "—" &&
        !restored.querySelector(".resource-state").textContent.includes("不可达"),
        "display last observation and the open monitoring gap before the collector replies");
    }
    takeResource("watch_local_resources").reject("local probe unavailable");
    await Promise.resolve();
    checkWorkspace("local sampling failure");
    check(local.dataset.health === "error" && local.querySelector(".resource-error").textContent.includes("local probe unavailable") &&
      document.querySelector("#attention").textContent === "0", "local sampling failure is visible without affecting remote counts");
    const retryDeadline = Date.now() + 5000;
    while (!window.resourceCalls.some(q => q.name === "watch_local_resources") && Date.now() < retryDeadline) {
      await new Promise(resolve => setTimeout(resolve, 30));
    }
    takeResource("watch_local_resources").resolve(31);
    await Promise.resolve();
    const setItem = Storage.prototype.setItem;
    Storage.prototype.setItem = function(key, value) {
      if (key === "kagent.monitor.times.v1:本机") throw new Error("quota");
      return setItem.call(this, key, value);
    };
    takeResource("resource_snapshot", 31).resolve({...sample, resources:{...sample.resources, logical_cpus:8}});
    await Promise.resolve();
    Storage.prototype.setItem = setItem;
    local.querySelector("summary").click();
    check(local.open && local.dataset.health === "ok" && local.querySelector(".cpu").textContent === "0.0" &&
      local.querySelector(".load").textContent === "8" && local.querySelector(".mem").textContent === "3.5" &&
      local.querySelector(".resource-error").hidden && /文献/.test(local.innerText),
      "expand the pinned node and inspect Windows resources and its literature role after automatic recovery");
    local.querySelector("summary").click();
    check(!window.requests.some(q=>q.host === "本机") && !window.resourceCalls.some(q=>q.name === "watch_resources" && q.host === "本机"),
      "local monitoring never uses the SSH transport");
    check(local.querySelector(".resource-gap").textContent.includes("最近监测空档"),
      "a new Windows sample closes the interruption from before restart");
    const realNow = Date.now;
    try {
      const localModel = panels.get("本机");
      Date.now = () => sample.last_success_ms + 45000;
      renderSampleTimes(localModel, sample.last_success_ms);
      check(!local.querySelector(".resource-gap").textContent.includes("等待新样本"), "a 45-second-old observation is still current");
      Date.now = () => sample.last_success_ms + 45001;
      renderSampleTimes(localModel, sample.last_success_ms);
      check(local.querySelector(".resource-gap").textContent.includes("等待新样本") && local.dataset.health === "ok",
        "expiry opens a monitoring gap without declaring a probe failure");
      renderSampleTimes(localModel, Date.now());
      const gap = JSON.parse(localStorage.getItem("kagent.monitor.times.v1:本机")).gap;
      check(gap.from === sample.last_success_ms && gap.to === Date.now(), "a fresh observation closes and persists the local gap");
    } finally { Date.now = realNow; }
    const oldRequest = next("node-a");
    const originalWatchA = takeResource("watch_resources", "node-a");
    check(originalWatchA.helper === "/opt/kagent/probe.py", "register the host-specific helper for task dispatch");
    takeResource("watch_resources", "node-b").resolve(7);
    await Promise.resolve();
    document.getElementById("projects-back").click();
    const activeHome = await projectDocument();
    takeResource("resource_snapshot", 7).resolve(sample);
    await Promise.resolve();
    check(!window.released.includes(7) && b.dataset.health === "ok",
      "a remote observation received on the separate home page updates the original subscription");
    activeHome.getElementById("workspace-tab").click();
    check(panel("node-b") === b && document.body.dataset.view === "workspace", "return reuses the same terminal panel");
    openTerminalTools();
    const restoredRecord = JSON.parse(localStorage.getItem("kagent.monitor.times.v1:node-b"));
    check(restoredRecord.gap.from === window.previousSample && restoredRecord.gap.to === sample.last_success_ms &&
      b.querySelector(".resource-gap").textContent.includes("最近监测空档"),
      "the first new remote sample closes and persists the gap across restart");
    check(b.querySelector(".cpu").textContent === "0.0" && !b.querySelector("progress").hidden,
      "zero CPU should be valid even while SSH terminal request is pending");
    check(b.querySelector(".mem").textContent === "3.5" && b.querySelector(".load").textContent === "—",
      "convert memory bytes to GiB and preserve missing field");
    check(document.querySelector("#healthy").textContent === "1" && a.querySelector(".cpu").textContent === "—",
      "summary and pending host");
    const longCommand = {...job("x", "<strong>literal log</strong>"), command: "ls -la " + "very-long-project-name/".repeat(12)};
    const completed = {...job("finished", "calculation failed"), exit_code:3};
    next("node-b").resolve([longCommand, job("y", "job two"), completed]);
    await Promise.resolve();
    check(b.querySelector(".screen").textContent === "<strong>literal log</strong>" && !b.querySelector(".screen strong"), "untrusted terminal text");
    for (const host of [a, b]) {
      chooseHost(host.getAttribute("aria-label"));
      check(showing(host) && !showing(workstation) && !showing(host === a ? b : a), "host selection shows just its named terminal");
      const screen = host.querySelector(".screen");
      const rect = screen.getBoundingClientRect();
      const style = getComputedStyle(screen);
      const innerTop = rect.top + screen.clientTop;
      let top = innerTop + parseFloat(style.paddingTop);
      let bottom = Math.min(innerTop + screen.clientHeight - parseFloat(style.paddingBottom),
        tools.getBoundingClientRect().bottom);
      for (let el = screen.parentElement; el; el = el.parentElement) {
        if (getComputedStyle(el).overflowY !== "visible") {
          const clip = el.getBoundingClientRect();
          top = Math.max(top, clip.top);
          bottom = Math.min(bottom, clip.bottom);
        }
      }
      check(bottom - top + 1 >= parseFloat(style.lineHeight),
        `each SSH card should expose a terminal line (${bottom-top}px visible on ${host.getAttribute("aria-label")}, viewport ${innerWidth}×${innerHeight}, screen top=${rect.top} height=${rect.height} client=${screen.clientHeight} scroll=${screen.scrollWidth}×${screen.scrollHeight}, terminal bottom=${host.getBoundingClientRect().bottom}, chat top=${document.querySelector("#chat-dock").getBoundingClientRect().top})`);
    }
    const resize = document.querySelector("#tools-resize");
    if (showing(resize)) {
      resize.dispatchEvent(new KeyboardEvent("keydown", {key:"Home", bubbles:true, cancelable:true}));
      const memory = b.querySelector(".mem").closest(".metric");
      check(tools.getBoundingClientRect().width === 300 &&
        memory.querySelector(".metric-value").getBoundingClientRect().right <= memory.getBoundingClientRect().right + 1,
        "the dock's minimum width still shows the remote memory value and unit in full");
    }
    const details = b.querySelector(".resources");
    const context = b.querySelector(".terminal-context");
    check(!details.open && context.getBoundingClientRect().height > 0 &&
      context.querySelector(".command code").textContent === longCommand.command &&
      context.querySelector(".directory").textContent === longCommand.workdir,
      "the running command and its working directory are visible without opening host details");
    details.querySelector("summary").click();
    check(details.open && details.querySelector(".full-command").textContent === longCommand.command,
      "host details retain the full command on compact cards");
    checkWorkspace("inspecting a server");
    details.querySelector("summary").click();
    check(a.querySelector(".refresh").disabled, "slow host remains pending while second host displays output");
    b.querySelector("select").value = "finished";
    b.querySelector("select").dispatchEvent(new Event("change"));
    check(b.querySelector(".state").textContent.includes("退出码 3") &&
      b.querySelector(".screen").textContent === "calculation failed", "a short finished task retains its output and exit code");
    b.querySelector("select").value = "y";
    b.querySelector("select").dispatchEvent(new Event("change"));
    check(b.querySelector(".screen").textContent === "job two", "select own job");
    b.querySelector(".refresh").click();
    next("node-b").reject("SSH offline");
    await Promise.resolve();
    check(b.querySelector(".screen").textContent === "job two" && b.dataset.state === "error", "offline last screen");
    b.querySelector(".refresh").click();
    next("node-b").resolve([]);
    await Promise.resolve();
    check(b.querySelector(".screen").textContent === "job two" && b.dataset.state === "idle", "show last screen on exit");
    chooseHost("node-a");
    a.querySelector(".remove").click();
    await new Promise(resolve => setTimeout(resolve, 0));
    check(!Array.from(hostPicker.options).some(option => option.value === "node-a") && hostPicker.value === "" && showing(workstation),
      "removing the selected host returns to the local terminal");
    document.querySelector("#add").click();
    check(document.activeElement === document.querySelector("#host"), "adding a host focuses SSH setup");
    const composer = document.querySelector("#chat-question");
    if (!document.querySelector("#chat-dock").inert) {
      composer.focus();
      check(document.activeElement === composer && document.querySelector("#chat-log").offsetHeight > 0,
        "SSH setup in the dock leaves the conversation visible and the composer usable");
    }
    document.querySelector("#host").value = "node-a";
    document.querySelector("#connect-form").requestSubmit();
    await new Promise(resolve => setTimeout(resolve, 0));
    check(Array.from(hostPicker.options).some(option => option.value === "node-a"), "adding a host restores it to the shared selector");
    next("node-a").resolve([job("new", "latest generation")]);
    await Promise.resolve();
    oldRequest.resolve([job("old", "stale generation")]);
    await Promise.resolve();
    check(panel("node-a").querySelector(".screen").textContent === "latest generation", "removed host response corrupted new panel");
    originalWatchA.resolve(1);
    await Promise.resolve();
    check(window.released.includes(1), "release the late subscription from removed panel");
    takeResource("watch_resources", "node-a").resolve(2);
    await Promise.resolve();
    const oldSample = takeResource("resource_snapshot", 2);
    panel("node-a").querySelector(".remove").click();
    await new Promise(resolve => setTimeout(resolve, 0));
    oldSample.resolve(sample);
    await Promise.resolve();
    check(window.released.includes(2) && document.querySelector("#healthy").textContent === "1", "release and discard stale snapshot");
    document.querySelector("#add").click();
    document.querySelector("#host").value = "node-a";
    document.querySelector("#connect-form").requestSubmit();
    await new Promise(resolve => setTimeout(resolve, 0));
    const legacy = JSON.parse(localStorage.getItem("kagent.terminals.hosts.v1"));
    check(legacy.some(entry => entry.kind === "local") && legacy.find(entry => entry.host === "node-a")?.helper === "/opt/kagent/probe.py",
      "native edits leave the original migration source available to another data directory");
    const saved = JSON.parse(sessionStorage.getItem("fixture.fleet"));
    check(saved.length === 2 && saved.some(s => s.host === "node-a") && saved.every(s => s.host !== "本机"),
      "persist only remote host settings, dropping legacy local entries");
    const until = Date.now() + 5000;
    while (!window.resourceCalls.some(q => q.name === "resource_snapshot" && q.id === 7) && Date.now() < until) {
      await new Promise(resolve => setTimeout(resolve, 30));
    }
    takeResource("resource_snapshot", 7).resolve({...sample, status: "unreachable", stale: true,
      consecutive_failures: 3, error: "channel timeout"});
    await Promise.resolve();
    check(b.querySelector(".resource-state").textContent.includes("陈旧") &&
      b.querySelector(".resource-gap").textContent.includes("等待新样本") &&
      b.querySelector(".resource-error").textContent.includes("3") &&
      b.querySelector(".mem").textContent === "3.5" &&
      document.querySelector("#attention").textContent === "1" &&
      document.querySelector("#healthy").textContent === "0", "failed samples retain and label last valid values");
    const resumedAt = Date.now() + 5000;
    while (!window.resourceCalls.some(q => q.name === "resource_snapshot" && q.id === 7) && Date.now() < resumedAt) {
      await new Promise(resolve => setTimeout(resolve, 30));
    }
    const recovered = Date.now();
    takeResource("resource_snapshot", 7).resolve({...sample, last_success_ms:recovered});
    await Promise.resolve();
    const latestGap = JSON.parse(localStorage.getItem("kagent.monitor.times.v1:node-b")).gap;
    check(latestGap.from === sample.last_success_ms && latestGap.to === recovered &&
      b.dataset.health === "ok" && b.querySelector(".resource-gap").textContent.includes("最近监测空档"),
      "resume normal health and remember the last interruption without reusing the old gap");
    if (!tools.hidden) toolsToggle.click();
    await exerciseChat();
    for (const card of document.querySelectorAll("#panels .host-panel")) card.querySelector(".remove").click();
    await new Promise(resolve => setTimeout(resolve, 0));
    check(!document.querySelector("#empty").hidden && local.isConnected && !window.released.includes(31),
      "removing all remote servers keeps the local node subscribed");
    checkWorkspace("no configured servers");
    window.dispatchEvent(new PageTransitionEvent("pagehide", {persisted:false}));
    check(window.released.includes(31), "closing the desktop releases the active local subscription");
    localStorage.setItem("kagent.terminals.hosts.v1", "{broken");
    sessionStorage.setItem("fixture.testReopen", "true");
    restart();
  } catch (err) {
    await fetch("/report", {method: "POST", body: String(err.stack || err)});
  }
}

async function checkProjectHome() {
  const workspace = id => document.getElementById(id);
  let home = await projectDocument();
  const sel = id => home.getElementById(id);
  const check = (value, label) => { if (!value) throw Error(label); };
  const settle = () => new Promise(resolve => setTimeout(resolve, 0));
  async function backToHome() {
    workspace("projects-back").click();
    home = await projectDocument();
  }
  const frameBox = workspace("project-page").getBoundingClientRect();
  const commandBar = workspace("app-command-bar").getBoundingClientRect();
  check(document.body.dataset.view === "home" && !sel("project-empty").hidden &&
    !document.getElementById("project-new") && !home.getElementById("chat-dock") &&
    frameBox.x <= 1 && Math.abs(frameBox.top - commandBar.bottom) <= 1 && Math.abs(frameBox.width - innerWidth) <= 1 &&
    Math.abs(frameBox.bottom - innerHeight) <= 1 &&
    !workspace("chat-dock").getClientRects().length && !workspace("fleet-workspace").getClientRects().length &&
    !workspace("projects-back").getClientRects().length &&
    window.resourceCalls.some(call => call.name === "watch_local_resources"),
    "projects.html occupies the window below the command bar while monitoring continues in the background");
  for (const id of ["project-new", "project-open", "project-manual", "workspace-tab", "home-settings"]) {
    const button = sel(id);
    button.scrollIntoView({block:"nearest"});
    const rect = button.getBoundingClientRect();
    check(rect.height > 0 && button.contains(home.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2)),
      "home action must be reachable at this window size: " + id);
  }
  check(sel("project-filter").hidden, "the empty project list has no search field");
  for (const tab of ["workflows", "skills"]) {
    home.querySelector('[data-home-settings="' + tab + '"]').click();
    await settle();
    check(workspace("workspace-settings").open &&
      document.querySelector('[data-settings-tab="' + tab + '"]').getAttribute("aria-current") === "page",
      "home opens the matching research settings page for " + tab);
    workspace("settings-back").click();
  }
  sel("home-settings").click(); await settle();
  check(workspace("workspace-settings").open && workspace("extension-pubmed").checked &&
    workspace("extensions-refresh").disabled, "home settings exposes the global PubMed switch without a project");
  const search = workspace("settings-search");
  for (const [query,tab] of [["PubMed","mcp"],["方法审读","skills"]]) {
    search.value = query;
    search.dispatchEvent(new Event("input"));
    const matches = [...workspace("settings-search-results").querySelectorAll("button")];
    check(matches.length && matches.every(item => item.dataset.resultTab === tab), "search routes separately to " + tab);
    matches[0].click();
    await settle();
  }
  const skills = [...document.querySelectorAll("#extensions-skills-builtins input")];
  check(skills.length === 6 && skills.every(input=>input.checked), "all six built-in research skills start enabled");
  workspace("extension-paper-methods-review").click(); await settle();
  check(!workspace("extension-paper-methods-review").checked && workspace("extension-paper-comparison").checked &&
    !window.extensionQueries.length, "home can save an individual skill without opening a project or refreshing its inventory");
  workspace("settings-back").click();
  sel("home-settings").click();
  document.querySelector('[data-settings-tab="general"]').click();
  workspace("library-model").click();
  check(document.body.dataset.view === "workspace" && !workspace("chat-model-picker").hidden,
    "the home settings model shortcut opens the workspace picker");
  workspace("chat-model-toggle").click();
  await backToHome();
  sel("home-settings").click();
  document.querySelector('[data-settings-tab="servers"]').click();
  workspace("library-servers").click();
  await settle();
  check(document.body.dataset.view === "home" && !workspace("runtime-connect").hidden &&
    workspace("runtime-local").textContent.includes("Windows 本机") &&
    workspace("runtime-powershell").textContent.endsWith("powershell.exe") && workspace("runtime-ssh").textContent === "未检测到",
    "home environment settings report real tool paths and open the inline SSH form");
  workspace("runtime-cancel").click();
  workspace("settings-back").click();
  sel("project-open").click();
  await settle();
  check(!window.projectCalls.length && document.body.dataset.view === "home", "cancelling folder selection leaves home intact");
  sel("workspace-tab").click();
  checkWorkspace("entering the workspace without a project");
  check(!workspace("project-page").getClientRects().length, "the project page leaves the workspace viewport");
  workspace("chat-question").value = "保留科研草稿";
  workspace("chat-question").dispatchEvent(new Event("input", {bubbles:true}));
  const traverse = async (direction, expectedView, expectedHash) => {
    history[direction]();
    const deadline = Date.now() + 3000;
    while (document.body.dataset.view !== expectedView && Date.now() < deadline) {
      await new Promise(resolve => setTimeout(resolve, 10));
    }
    check(document.body.dataset.view === expectedView && location.hash === expectedHash,
      "browser " + direction + " restores the " + expectedView + " page");
  };
  await traverse("back", "home", "#/projects");
  await traverse("forward", "workspace", "#/workspace");
  check(workspace("chat-question").value === "保留科研草稿", "history traversal preserves the live draft");
  await backToHome();
  sel("project-new").click();
  check(sel("project-dialog").open && home.activeElement === sel("project-name"), "new project focuses the project name");
  sel("project-name").value = "论文 基线";
  window.chosenFolder = "C:\\Research";
  sel("project-browse").click();
  await settle();
  check(sel("project-path").value === window.chosenFolder, "the native picker fills the parent folder");
  window.projectFailure = "目标文件夹已经存在";
  sel("project-submit").click();
  await settle();
  check(sel("project-dialog").open && sel("project-form-error").textContent.includes(window.projectFailure) &&
    sel("project-name").value === "论文 基线", "a failed create keeps editable inputs and explains the collision");
  window.projectFailure = null;
  sel("project-submit").click();
  await settle();
  const folder = "C:\\Research\\论文 基线";
  check(!sel("project-dialog").open && document.body.dataset.view === "workspace" &&
    workspace("workspace-project-name").title === folder && workspace("chat-question").value === "保留科研草稿",
    "creating a project enters the workspace without replacing the draft");
  openTerminalTools();
  const terminal = workspace("local-output");
  check(workspace("local-directory").textContent === folder &&
    terminal.textContent.includes("Get-Location") && terminal.textContent.includes(folder),
    "project entry displays the real local command and its returned working directory");
  workspace("local-list").click();
  await settle();
  check(window.shellCalls.at(-1).projectPath === folder && window.shellCalls.at(-1).action === "list" &&
    terminal.textContent.includes("<em>论文.pdf</em>") && !terminal.querySelector("em"),
    "local directory listing runs only in the selected project and renders literal output");
  const operation = id => terminal.querySelector('details[data-operation-id="' + id + '"]');
  const output = entry => entry?.querySelector("pre");
  const summary = entry => entry?.querySelector("summary");
  const waitForTerminal = async (condition, label) => {
    const deadline = Date.now() + 3500;
    while (!condition() && Date.now() < deadline) await new Promise(resolve => setTimeout(resolve, 25));
    check(condition(), label);
  };
  const listing = [...terminal.querySelectorAll("details")].find(entry => summary(entry)?.textContent.includes("Get-ChildItem"));
  check(listing?.open && output(listing)?.textContent === "<em>论文.pdf</em>" && output(listing).getClientRects().length,
    "the new PowerShell operation displays the actual output by default");
  summary(listing).click();
  check(!listing.open && !listing.innerText.includes("论文.pdf") && listing.innerText.includes("完成"),
    "collapsing a PowerShell command keeps its name and completion status visible");
  const pubmed = {id:100, source:"research", command:"PubMed MCP · 查题录", state:"running",
    output:"已接收题录\n  1. <strong>研究题名</strong>"};
  const crossref = {id:101, source:"research", command:"Crossref · 检索书目", state:"running", output:"正在读取书目"};
  window.setLocalConsoleEntry(folder, pubmed);
  window.setLocalConsoleEntry(folder, crossref);
  await waitForTerminal(() => operation(pubmed.id) && operation(crossref.id), "render two independent research operations");
  const pubmedEntry = operation(pubmed.id);
  const crossrefEntry = operation(crossref.id);
  check(pubmedEntry.open && crossrefEntry.open && !listing.open &&
    output(pubmedEntry).textContent === pubmed.output && !output(pubmedEntry).querySelector("strong") &&
    output(crossrefEntry).textContent === crossref.output &&
    summary(pubmedEntry).textContent.includes("执行中") && summary(pubmedEntry).textContent.includes(pubmed.command),
    "show running tool output as literal multiline text and keep the earlier shell command collapsed");
  summary(pubmedEntry).click();
  check(!pubmedEntry.open && crossrefEntry.open && !pubmedEntry.innerText.includes("研究题名"),
    "collapsing one running tool keeps concurrent tool output visible");
  const coverage = "本批新增 2 条，累计取得 7 条，检索共匹配 28 条";
  const pubmedResult = pubmed.output + "\n" + coverage;
  window.setLocalConsoleEntry(folder, {...pubmed, state:"succeeded", output:pubmedResult});
  window.setLocalConsoleEntry(folder, {...crossref, state:"failed", output:"请求超时"});
  await waitForTerminal(() => summary(operation(pubmed.id))?.textContent.includes("完成") &&
    summary(operation(crossref.id))?.textContent.includes("失败"), "apply success and failure to the matching operations");
  check(operation(pubmed.id) === pubmedEntry && !pubmedEntry.open && crossrefEntry.open &&
    output(crossrefEntry).textContent === "请求超时" && output(crossrefEntry).getClientRects().length,
    "a poll preserves the chosen fold state and exposes failure output");
  check(output(pubmedEntry).querySelector('[data-output-role="count"]')?.textContent === coverage,
    "highlight new, collected and matching records within a folded search step");
  check(getComputedStyle(crossrefEntry.querySelector(".local-operation-state")).color !==
    getComputedStyle(pubmedEntry.querySelector(".local-operation-state")).color,
    "a terminal failure can be distinguished from a completed search by status text and color");
  summary(pubmedEntry).click();
  check(pubmedEntry.open && output(pubmedEntry).textContent === pubmedResult && output(pubmedEntry).getClientRects().length,
    "reopening a completed tool shows the full recorded output");
  const catalogButton = workspace("chat-add-examples").querySelector("[data-local-catalog]");
  check(catalogButton.dataset.draft === '在本机的 "' + folder + '" 整理文献目录' && !window.chatRequests.length,
    "the local research action uses the selected project and awaits an explicit send");
  await backToHome();
  const row = sel("project-list").querySelector("button");
  check(row && row.title === folder && sel("project-empty").hidden, "home lists the selected folder");
  window.projectFailure = "文件夹已移动";
  row.click();
  await settle();
  check(sel("project-error").textContent.includes(window.projectFailure) && document.body.dataset.view === "home",
    "a missing recent folder reports the error without changing the workspace");
  window.projectFailure = null;
  sel("project-manual").click();
  check(sel("project-name-field").hidden && home.activeElement === sel("project-path"),
    "opening an existing folder takes a path without a new name");
  sel("project-path").value = folder;
  sel("project-submit").click();
  await settle();
  check(window.projectCalls.at(-1).name === "project_open" && window.projectCalls.at(-1).path === folder &&
    document.body.dataset.view === "workspace", "manual open validates and enters the selected folder");
  await backToHome();
  window.chosenFolder = "C:\\研究\\课题二";
  sel("project-open").click();
  await settle();
  check(workspace("workspace-project-name").title === window.chosenFolder &&
    window.resourceCalls.filter(call => call.name === "watch_local_resources").length === 1,
    "switching folders updates the active project without restarting monitoring");
  check(terminal.textContent.includes(window.chosenFolder) && !terminal.textContent.includes("论文.pdf"),
    "the new project does not inherit the previous local transcript");
  await backToHome();
  const filter = sel("project-search");
  const searchProjects = query => {
    filter.value = query;
    filter.dispatchEvent(new Event("input"));
    return [...sel("project-list").querySelectorAll("button")];
  };
  check(!sel("project-filter").hidden && searchProjects("rESeaRch")[0]?.title === folder &&
    !sel("project-list").querySelector(".recent-label"), "filter matches a path regardless of case and keeps last-opened identity");
  check(searchProjects("课题二").length === 1 && sel("project-list").querySelector(".recent-label"),
    "filter by project name retains the last-opened label");
  check(searchProjects("不存在的项目").length === 0 && !sel("project-no-match").hidden && sel("project-empty").hidden,
    "empty filter results are distinct from a new user's empty library");
  const recent = searchProjects("");
  check(recent.length === 2 && recent[1].title === folder, "reopened folders appear once in most-recent order");
  recent[1].click();
  await settle();
  check(document.body.dataset.view === "workspace" && workspace("workspace-project-name").title === folder,
    "choosing a recent project validates the directory and restores its research template");
  check(terminal.textContent.includes("论文.pdf") &&
    window.shellCalls.filter(call => call.projectPath === folder && call.action === "location").length === 1,
    "going back restores earlier command output without executing the command again");
  await traverse("back", "home", "#/projects");
  home = await projectDocument();
  sel("workspace-tab").click();
  check(workspace("workspace-project-name").title === window.chosenFolder,
    "returning to a previous project's home resumes the project associated with that history entry");
  workspace("chat-question").value = "";
  workspace("chat-question").dispatchEvent(new Event("input", {bubbles:true}));
}

async function checkFirstRun() {
  const check = (condition, message) => { if (!condition) throw Error(message); };
  const sel = selector => document.querySelector(selector);
  await new Promise(resolve => setTimeout(resolve, 0));
  checkWorkspace("first launch");
  openTerminalTools();
  check(sel("#empty").getClientRects().length && !sel(".host-panel"), "first launch reports no connected SSH hosts");
  const local = sel("#local-node");
  check(local && !sel("#add-local") && !local.querySelector(".remove") &&
    window.resourceCalls.filter(q => q.name === "watch_local_resources").length === 1 &&
    !window.resourceCalls.some(q => q.name === "watch_resources") && !window.requests.length,
    "the local workstation subscribes automatically before adding any SSH hosts");
  check(!sel("#empty img") && ["::before","::after"].every(pseudo => !getComputedStyle(sel("#empty"), pseudo).backgroundImage.includes("url(")),
    "the empty remote section presents its connection status without a hardware illustration");
  sel("#tools-close").click();
  check(!sel("#chat-empty").hidden && !sel(".chat-turn"), "first launch presents an empty conversation when tools close");

  const input = sel("#chat-question");
  sel("#chat-welcome-question").click();
  check(input.value && document.activeElement === input && !window.chatRequests.length,
    "framing a research question begins an editable draft");

  const draft = input.value;
  openTerminalTools();
  sel("#add").click();
  check(!sel("#fleet-workspace").hidden && !sel("#connection").hidden && document.activeElement === sel("#host"),
    "adding a server reveals the collapsed terminal panel and opens SSH setup");
  sel("#cancel").click();
  check(sel("#connection").hidden, "cancelling first host setup hides the form");
  sel("#tools-close").click();
  check(input.value === draft && !window.chatRequests.length, "returning to the conversation preserves the chat draft");

  const publicSearch = sel('#chat-add-examples [data-draft="检索文献：graph neural networks"]');
  input.select();
  sel("#chat-templates-toggle").click();
  sel("#chat-add-examples-toggle").click();
  publicSearch.click();
  const hint = sel("#literature-hint");
  check(input.value === publicSearch.dataset.draft && !hint.hidden && hint.textContent.includes("Crossref") &&
    hint.textContent.includes("关键词") && !window.chatRequests.length,
    "selecting a public search discloses the keyword destination before the user sends it");
  sel("#chat-send").click();
  const request = window.chatRequests.shift();
  check(request?.question === publicSearch.dataset.draft && sel("#chat-status").textContent.includes("Crossref"),
    "submit an explicit literature request and show search progress");
  const source = "DOI：https://doi.org/10.1234.5/graphs/a%231";
  const answer = [
    "1. <img src=x onerror=alert(1)>",
    source,
    "DOI：https://doi.org.evil.test/10.1234/no",
    "DOI：https://doi.org/10.1234/escape%0Atext",
    "DOI：https://doi.org/10.1234/%ZZ",
  ].join("\n");
  window.turns.push({user:"讨论论文", answer:source, action:"discuss", mode:"model", evidence:[]},
    {user:"模型回复", answer:source, action:"literature_search", mode:"model", evidence:[]},
    {user:"整理文献目录", answer:source, action:"research", mode:"local", evidence:[]});
  request.complete({user: request.question, answer, action:"literature_search", mode:"local", evidence:[]});
  await new Promise(resolve => setTimeout(resolve, 0));
  const log = sel("#chat-log");
  const links = log.querySelectorAll(".doi-source");
  const link = links[0];
  check(hint.hidden && links.length === 1 && !log.querySelector("img,a") &&
    log.textContent.includes("<img") && log.textContent.includes("evil.test") && !window.openedDois.length,
    "external metadata stays text and only a confirmed DOI line in the search result becomes a control");
  link.focus();
  check(link.tagName === "BUTTON" && link.tabIndex === 0 && document.activeElement === link &&
    link.getAttribute("aria-label").includes("浏览器"), "the source can be activated with native keyboard controls");
  window.openDoiError = "系统浏览器不可用";
  link.click();
  await new Promise(resolve => setTimeout(resolve, 0));
  const notice = link.closest(".chat-body").querySelector("[role=alert]");
  check(!notice.hidden && notice.textContent.includes(window.openDoiError) && document.activeElement === link &&
    !link.hasAttribute("aria-busy"),
    "a failed external open stays visible in the originating turn and can be retried");
  window.openDoiError = null;
  link.click();
  await new Promise(resolve => setTimeout(resolve, 0));
  check(notice.hidden && window.openedDois.length === 2 && window.openedDois.every(doi=>doi==="10.1234.5/graphs/a#1"),
    "a DOI click passes only the decoded identifier to native IPC");
  input.value = "文献图谱";
  sel("#chat-templates-toggle").click();
  sel("#chat-add-examples-toggle").click();
  sel("#chat-templates [data-iterate]").click();
  check(input.value === "调研文献：文献图谱" && !hint.hidden && hint.textContent.includes("本地模式") && sel("#review-budget").hidden,
    "selecting iterative research preserves the topic and explains the local fallback");
  sel("#chat-model-toggle").click(); await new Promise(resolve => setTimeout(resolve, 0));
  sel('#chat-model-options [data-provider="deepseek"]').click();
  window.modelWrites.at(-1).save(); await new Promise(resolve => setTimeout(resolve, 0));
  const limit = sel("#review-max-iterations");
  const setLimit = value => { limit.value = value; limit.dispatchEvent(new Event("input")); };
  check(!sel("#review-budget").hidden && sel("#review-default").textContent.includes("6") && !limit.value,
    "the model-backed draft shows the effective application default");
  const literatureDraft = input.value;
  input.value = "科研计划：核对两个实验；文献：图学习；指标：accuracy；node-a /lab";
  input.dispatchEvent(new Event("input"));
  setLimit("7");
  sel("#chat-send").click();
  const planned = window.chatRequests.shift();
  check(planned.maxIterations === 7 && planned.modelSelection.provider === "deepseek",
    "a research plan freezes the displayed task budget and model when sent");
  planned.reject("临时失败"); await new Promise(resolve => setTimeout(resolve, 0));
  input.value = literatureDraft;
  input.dispatchEvent(new Event("input"));
  checkWorkspace("iterative research budget visible");
  const sendBox = sel("#chat-send").getBoundingClientRect();
  check(sendBox.height > 0 && sendBox.bottom <= innerHeight && limit.getBoundingClientRect().width > 0,
    "the override and send controls remain visible at the current window size");
  for (const invalid of ["0", "2.5", "4294967296"]) {
    setLimit(invalid);
    check(sel("#chat-send").disabled && !sel("#review-budget-error").hidden, "a draft with an invalid override cannot start");
  }
  setLimit("32");
  sel("#chat-send").click();
  const first = window.chatRequests.shift();
  check(first.maxIterations === 32 && limit.disabled, "capture and lock a per-run budget above 20");
  window.emitAgentTrace({request_id:first.requestId,elapsed_ms:300,steps:[
    {id:1,label:"连接检索服务",state:"running",output:"正在连接本机模拟服务"}
  ]});
  first.reject("临时失败"); await new Promise(resolve => setTimeout(resolve, 0));
  const failedTrace = [...log.querySelectorAll("details.agent-run-receipt")].at(-1);
  check(failedTrace?.textContent.includes("正在连接本机模拟服务") && failedTrace.textContent.includes("临时失败"),
    "a failed send exposes the error and the tool output already observed");
  sel("#chat-send").click();
  const retry = window.chatRequests.shift();
  check(retry.requestId === first.requestId && retry.maxIterations === 32, "retry an identical request with the same snapshot");
  retry.reject("临时失败"); await new Promise(resolve => setTimeout(resolve, 0));
  setLimit("8"); sel("#chat-send").click();
  const review = window.chatRequests.shift();
  check(review?.question === literatureDraft && input.value === "" && review.requestId !== first.requestId && review.maxIterations === 8,
    "changing the budget starts a distinct request");
  const event = {request_id:review.requestId, iteration:2, max_iterations:8, max_search_pages:2,
    max_context_sources:3, tool_calls:1, phase:"thinking"};
  const hasCounters = text => /模型决策\s*\d|工具调用\s*\d|检索请求\s*\d|每轮上下文/.test(text);
  const progressText = () => log.querySelector(".agent-run-progress")?.textContent ?? "";
  const findTurn = user => [...log.querySelectorAll(".chat-turn")]
    .findLast(row => row.querySelector(".chat-user").textContent === user);
  const checkProgress = (text, message) =>
    check(progressText().includes(text) && !hasCounters(progressText()), message);
  const pendingTrace = log.querySelector("details.agent-run-progress");
  check(pendingTrace?.open && pendingTrace.querySelector("summary")?.textContent.trim(),
    "sending immediately opens an execution transcript before the first IPC event");
  const initialTrace = pendingTrace.textContent;
  window.emitAgentTrace({request_id:"another-session",elapsed_ms:10,steps:[
    {id:1,label:"其他会话",state:"running",output:"错误的输出"}
  ]});
  window.emitAgentProgress({...event, request_id:"another-session"});
  check(pendingTrace.textContent === initialTrace, "ignore unrelated requests in the active window");
  window.emitAgentProgress(event);
  checkProgress("正在分析请求", "show the current activity without accounting details");
  window.emitAgentProgress({...event, phase:"searching", tool_calls:1});
  checkProgress("正在检索", "describe a search without inventing the source name");
  check(!progressText().includes("Crossref"), "do not assume a source for an unnamed search");
  window.emitAgentProgress({...event, phase:"searching", tool:"Crossref", tool_calls:2});
  checkProgress("Crossref", "identify the actual source while it runs");
  check(pendingTrace.querySelector('[data-step-id="search-1"]')?.dataset.state === "unconfirmed",
    "a different search starting cannot certify the previous search succeeded");
  window.emitAgentProgress({...event, tool_calls:2});
  checkProgress("正在整理结果", "show synthesis after a named search");
  check(pendingTrace.querySelector('[data-step-id="search-2"]')?.dataset.state === "unconfirmed" &&
    !pendingTrace.querySelector('[data-state="succeeded"]'), "a thinking event carries no tool result");
  check(progressText().includes("Crossref"), "keep the source visible while organizing its results");
  const nextPage = {...event, phase:"searching", tool:"Crossref · 第 2 批", tool_calls:3};
  window.emitAgentProgress(nextPage);
  window.emitAgentProgress(nextPage);
  check([...pendingTrace.querySelectorAll(".agent-trace-label")].map(el => el.textContent).join("|") ===
    "正在检索资料|Crossref|Crossref · 第 2 批", "progress alone preserves each actual search and ignores duplicate notifications");
  const queryStep = {id:2,label:"Crossref · 查询书目",source:"research",state:"running",output:"检索词 · 文献图谱"};
  const decisionStep = {id:1,label:"分析请求",source:"model",state:"succeeded",output:"已选择 Crossref"};
  const completedQuery = {...queryStep,state:"succeeded",output:queryStep.output + "\n取得 1 条资料\n[1] 图文献记录 <em>原文</em> · 题录\nDOI 10.1234/verified"};
  const namedStep = id => pendingTrace.querySelector('details.agent-trace-step[data-step-id="' + id + '"]');
  window.emitAgentTrace({request_id:review.requestId,elapsed_ms:1200,steps:[decisionStep,queryStep]});
  const liveQuery = namedStep(queryStep.id);
  check(liveQuery?.open && liveQuery.querySelector("pre")?.textContent === queryStep.output,
    "show the running tool and its actual input inside the conversation");
  const lateFailure = {id:0,label:"先前的查询",source:"research",state:"failed",output:"查询超时"};
  window.emitAgentTrace({request_id:review.requestId,elapsed_ms:1201,omitted_steps:1,steps:[lateFailure,decisionStep,queryStep]});
  check(pendingTrace.querySelector(".agent-trace-step") === namedStep(0) && namedStep(0).textContent.includes("查询超时") &&
    namedStep(queryStep.id) === liveQuery && pendingTrace.textContent.includes("部分步骤已省略"),
    "a restored failure appears at its original position without replacing a running row");
  const focused = liveQuery.querySelector("summary");
  focused.focus();
  window.emitAgentTrace({request_id:review.requestId,elapsed_ms:1202,steps:[decisionStep,queryStep]});
  check(document.activeElement === focused, "evicting an unrelated row preserves keyboard focus");
  check(getComputedStyle(liveQuery.querySelector(".agent-trace-state")).color !==
    getComputedStyle(namedStep(decisionStep.id).querySelector(".agent-trace-state")).color,
    "the currently running tool has a distinct status color from a completed model request");
  liveQuery.querySelector("summary").click();
  pendingTrace.querySelector("summary").click();
  const secondPage = {id:3,label:"Crossref · 第 2 批",source:"research",state:"succeeded",output:"本批新增 1 条，累计取得 2 条"};
  window.emitAgentTrace({request_id:review.requestId,elapsed_ms:6400,steps:[decisionStep,completedQuery,secondPage]});
  check(!pendingTrace.open && namedStep(queryStep.id) === liveQuery && !liveQuery.open &&
    liveQuery.querySelector("pre").textContent === completedQuery.output,
    "updates retain the user's group and operation folds while new output arrives");
  pendingTrace.querySelector("summary").click();
  liveQuery.querySelector("summary").click();
  check(!liveQuery.querySelector("em") && liveQuery.innerText.includes("图文献记录 <em>原文</em>"),
    "expanding a finished command exposes the complete output as literal text");
  const pubmedTool = "PubMed MCP · 查题录";
  const emptyOutput = "检索词 · 肝癌\n文献工具没有返回匹配资料。";
  const skillStep = {id:32,source:"skill",label:"加载科研技能",state:"succeeded",output:"已加载 文献证据综述 (literature-evidence)"};
  window.turns.push({user:"上次结果", mode:"replay", action:"literature_search", answer:"未找到书目。"},
    {user:"旧记录里的肝癌检索", request_id:"26671f8e-c322-43f6-af57-b78e283083b3", mode:"model", action:"research",
      answer:"科研回答 · " + pubmedTool + " · 文献证据综述\n\n文献工具没有返回匹配资料。",
      research_tool:{label:pubmedTool,status:"no_results"}, execution_trace:{elapsed_ms:6000,steps:[
        {id:31,label:"分析对话请求 · OpenAI · model",state:"succeeded",output:"模型建议检索资料，正在核对科研工具。"},
        {id:32,label:skillStep.label,state:"succeeded",output:skillStep.output},
        {id:33,label:pubmedTool,state:"succeeded",output:"检索词 · liver cancer\n取得 1 条资料\n[1] 研究 · 题录\nPMID 33241247"},
        {id:34,label:pubmedTool,state:"succeeded",output:emptyOutput}
      ]}},
    {user:"旧版调研", mode:"model", action:"literature_search", answer:"服务暂时不可用。",
      agent_run:{iterations:2,max_iterations:8,tool_calls:1,stop_reason:"model_error"}},
    {user:"上次的轮数上限", mode:"model", action:"research", answer:"已交付本次书目。",
      agent_run:{iterations:3,max_iterations:3,tool_calls:1,stop_reason:"iteration_limit"}},
    {user:"旧版普通对话", mode:"model", action:"discuss", answer:"可以继续。",
      agent_run:{iterations:1,max_iterations:10,tool_calls:0,stop_reason:"completed"}});
  review.complete({request_id:review.requestId, user:review.question, mode:"model", action:"literature_search",
    answer:"DOI：https://doi.org/10.1234/unverified\nDOI：https://doi.org/10.1234/verified",
    research_tool:{label:"Crossref",status:"succeeded"},
    execution_trace:{elapsed_ms:6400,steps:[decisionStep,completedQuery,secondPage]},
    source_urls:["https://doi.org/10.1234/verified"], agent_run:{iterations:2,max_iterations:8,
      max_search_pages:2,max_context_sources:3,tool_calls:2,stop_reason:"search_page_limit"}});
  await new Promise(resolve => setTimeout(resolve, 0));
  const savedReview = findTurn(review.question);
  const receipt = savedReview?.querySelector("details.agent-run-receipt");
  const replay = findTurn("上次结果");
  check(replay?.querySelector(".turn-meta").textContent === "历史调研回执" && !replay.querySelector(".agent-run-receipt,.doi-source"),
    "a replay with no sources is a historical receipt without a new run or invented citations");
  check(!log.querySelector(".agent-run-progress") && receipt?.textContent.includes("Crossref") &&
    receipt.textContent.includes("已达到检索范围上限") && !hasCounters(receipt.textContent) &&
    receipt.querySelector(".agent-trace-time")?.textContent &&
    receipt.querySelector('details[data-step-id="2"] pre')?.textContent === completedQuery.output &&
    receipt.querySelector('details[data-step-id="3"] pre')?.textContent === secondPage.output,
    "the saved transcript keeps actual command output, elapsed time and the stop reason");
  const reviewAnswer = savedReview.querySelector(".chat-body:not(.chat-user)");
  check(receipt.textContent.includes("本次 2 页") &&
    findTurn("上次的轮数上限")?.textContent.includes("本次 3 轮") &&
    !findTurn("旧版调研")?.querySelector(".agent-budget-settings"),
    "only budget stops show the limit captured in that run");
  receipt.querySelector(".agent-budget-settings").click();
  check(sel("#workspace-settings").open && !sel('[data-settings-section="agent"]').hidden,
    "a budget stop opens the Agent settings from the receipt");
  sel("#settings-back").click();
  check(receipt.compareDocumentPosition(reviewAnswer) & Node.DOCUMENT_POSITION_FOLLOWING,
    "the activity receipt appears before the assistant's answer");
  check(reviewAnswer.querySelectorAll(".doi-source").length === 1 && reviewAnswer.querySelector(".doi-source").textContent.endsWith("/verified"),
    "only confirmed sources become links in the answer");
  const old = findTurn("旧版调研")?.querySelector(".agent-run-receipt");
  check(old?.textContent.includes("整理结果失败") && !hasCounters(old.textContent),
    "older runs keep an explanatory stop reason without an invented tool or counters");
  const oldChat = findTurn("旧版普通对话")?.querySelector("details.agent-run-receipt");
  check(oldChat?.hasAttribute("data-discussion") && !oldChat.open && oldChat.textContent.includes("模型回复") && !oldChat.textContent.includes("用时") &&
    !oldChat.textContent.includes("Crossref"), "legacy ordinary turns convey model work without inventing timing or tools");
  window.emitAgentProgress(event);
  check(!log.querySelector(".agent-run-progress"), "ignore progress delivered after completion");

  input.value = "帮我找几篇试验论文"; input.dispatchEvent(new Event("input")); sel("#chat-send").click();
  const pubmed = window.chatRequests.shift();
  window.emitAgentProgress({...event, request_id:pubmed.requestId, phase:"searching", tool:pubmedTool});
  checkProgress(pubmedTool, "show PubMed in the separate request without reusing the previous tool");
  check(!progressText().includes("Crossref"), "clear tool progress between requests");
  const emptySearch = {id:34,source:"research",label:pubmedTool,state:"no_results",
    output:"检索词 · 肝癌 → liver cancer\nPubMed 未找到与「liver cancer」匹配的题录。可减少限定词或更换同义词再检索。"};
  const pubmedSteps = [decisionStep,skillStep,emptySearch];
  for (const {id,label,source,state,output} of pubmedSteps) {
    window.setLocalConsoleEntry(pubmed.projectPath, {id:id + 300,command:label,source,state,output});
  }
  window.emitAgentTrace({request_id:pubmed.requestId,elapsed_ms:5500,steps:pubmedSteps});
  await new Promise(requestAnimationFrame);
  pubmed.complete({request_id:pubmed.requestId, user:pubmed.question, action:"research", mode:"model",
    answer:"文献工具没有返回匹配资料。", research_tool:{label:pubmedTool,status:"no_results"},
    execution_trace:{elapsed_ms:5500,steps:pubmedSteps},
    agent_run:{iterations:1,max_iterations:10,tool_calls:1,stop_reason:"evidence_exhausted"}});
  await new Promise(resolve => setTimeout(resolve, 0));
  const emptyReceipt = findTurn(pubmed.question)?.querySelector(".agent-run-receipt");
  check(emptyReceipt?.textContent.includes(pubmedTool) && emptyReceipt.textContent.includes("未找到匹配资料") &&
    !hasCounters(emptyReceipt.textContent), "a completed empty search retains its tool and outcome");
  const legacy = findTurn("旧记录里的肝癌检索");
  check(legacy.querySelector('[data-step-id="34"]').dataset.state === "no_results" &&
    legacy.querySelector('[data-step-id="33"]').dataset.state === "succeeded" &&
    ["31","32"].every(id => legacy.querySelector('[data-step-id="' + id + '"]').dataset.state === "succeeded"),
    "the old receipt marks only the empty PubMed search, preserving an earlier hit and unrelated completed steps");
  const root = document.documentElement;
  const previousTheme = root.dataset.theme;
  const color = node => getComputedStyle(node).color;
  for (const theme of ["dark","light"]) {
    root.dataset.theme = theme;
    const heading = legacy.querySelector(".research-answer-heading");
    const message = legacy.querySelector(".research-answer-empty");
    check(heading?.textContent.includes("文献证据综述") && message?.textContent.includes("没有返回匹配资料") &&
      color(heading) !== color(message), "the visible answer distinguishes its heading and the empty result in " + theme);
    for (const [scope, idAttr, offset, labelClass, stateClass] of [
      [emptyReceipt,"data-step-id",0,".agent-trace-label",".agent-trace-state"],
      [sel("#local-output"),"data-operation-id",300,".local-operation-command",".local-operation-state"],
    ]) {
      const labels = new Set();
      const rows = pubmedSteps.map(step => {
        const row = scope.querySelector("[" + idAttr + '="' + (step.id + offset) + '"]');
        check(row?.dataset.source === step.source && row.dataset.state === step.state &&
          row.querySelector("pre").textContent === step.output, "display exact output and source for " + step.label);
        labels.add(color(row.querySelector(labelClass)));
        return row;
      });
      check(labels.size === 3, "model, skill and research names have distinct visible colors in " + theme);
      const empty = rows[2];
      if (!empty.open) empty.querySelector("summary").click();
      const query = empty.querySelector('[data-output-role="query"]');
      const notice = empty.querySelector('[data-output-role="notice"]');
      check(query?.textContent.includes("肝癌") && notice?.textContent.includes("未找到") &&
        color(query) !== color(notice) && color(query) !== color(empty.querySelector("pre")) &&
        color(empty.querySelector(stateClass)) !== color(rows[0].querySelector(stateClass)) &&
        empty.querySelector(stateClass).textContent.includes("未找到匹配资料"),
        "query, empty result and status use their own visible emphasis in " + theme + " " + idAttr);
    }
    const hits = receipt.querySelector('[data-step-id="2"] pre');
    const count = hits.querySelector('[data-output-role="count"]');
    const citation = hits.querySelector('[data-output-role="citation"]');
    check(count && citation && color(count) !== color(hits) && color(citation) !== color(hits) && !hits.querySelector("em"),
      "retained search results highlight the record count and citation without interpreting markup in " + theme);
  }
  if (previousTheme) root.dataset.theme = previousTheme;
  else delete root.dataset.theme;

  input.value = "继续"; input.dispatchEvent(new Event("input")); sel("#chat-send").click();
  const discussion = window.chatRequests.shift();
  const stop = sel("#chat-stop");
  check(stop.hidden, "a normal model or remote task has no automatic research stop control");
  check(log.querySelector("details.agent-run-progress")?.open, "a plain continuation has a console from the start");
  const modelStep = {id:1,source:"model",label:"分析对话请求 · OpenAI · model",state:"succeeded",output:"已生成方向说明"};
  // A completed console command starts a fresh one-second polling interval.
  sel("#local-list").click();
  await new Promise(resolve => setTimeout(resolve, 0));
  const modelEntry = {id:201,source:"model",command:modelStep.label,state:"running",output:"已接收继续请求"};
  window.setLocalConsoleEntry(discussion.projectPath, modelEntry);
  window.emitAgentTrace({request_id:discussion.requestId,elapsed_ms:650,steps:[{...modelStep,state:"running",output:""}]});
  await new Promise(requestAnimationFrame);
  const consoleModel = sel('#local-output [data-operation-id="201"]');
  check(consoleModel?.querySelector("summary").textContent.includes("[模型]") &&
    consoleModel.querySelector("pre").textContent === modelEntry.output,
    "a live chat trace refreshes the project terminal on the next frame without waiting for a poll");
  check(progressText().includes(modelStep.label), "the actual model-only work is visible while waiting");
  discussion.complete({request_id:discussion.requestId, user:discussion.question, action:"discuss", mode:"model",
    answer:"可以补充希望关注的方向。", execution_trace:{elapsed_ms:1700,steps:[modelStep]},
    agent_run:{iterations:1,max_iterations:10,tool_calls:0,stop_reason:"completed"}});
  await new Promise(resolve => setTimeout(resolve, 0));
  const ordinary = findTurn(discussion.question);
  const modelReceipt = ordinary?.querySelector("details.agent-run-receipt");
  const ordinaryAnswer = ordinary?.querySelector(".chat-body:not(.chat-user)");
  check(ordinaryAnswer?.textContent.includes("关注的方向") &&
    modelReceipt?.hasAttribute("data-discussion") && !modelReceipt.open &&
    (ordinaryAnswer.compareDocumentPosition(modelReceipt) & Node.DOCUMENT_POSITION_FOLLOWING) &&
    modelReceipt?.querySelector("details.agent-trace-step pre")?.textContent === modelStep.output &&
    !modelReceipt.textContent.includes("PubMed") && !hasCounters(modelReceipt.textContent),
    "ordinary replies keep their real model-only transcript without fabricating a research call");
  modelReceipt.querySelector("summary").click();
  check(modelReceipt.open && modelReceipt.querySelector("pre").checkVisibility(),
    "expanding the completed discussion shows its original model output");

  input.value = "解释一下这个术语"; input.dispatchEvent(new Event("input")); sel("#chat-send").click();
  const inspected = window.chatRequests.shift();
  const running = log.querySelector(".agent-run-progress");
  running.querySelector("summary").click();
  running.querySelector("summary").click();
  inspected.complete({request_id:inspected.requestId, user:inspected.question, action:"discuss", mode:"model",
    answer:"已给出术语说明。", execution_trace:{elapsed_ms:300,steps:[modelStep]}});
  await new Promise(resolve => setTimeout(resolve, 0));
  check(findTurn(inspected.question)?.querySelector(".agent-run-receipt[data-discussion]") === running && running.open,
    "finishing a discussion preserves the disclosure the user opened while waiting");

  input.value = "接着查找睡眠研究"; input.dispatchEvent(new Event("input")); sel("#chat-send").click();
  const controlled = window.chatRequests.shift();
  window.emitAgentControl({request_id:discussion.requestId, can_stop:true});
  check(stop.hidden, "ignore stale control events for a previous request");
  window.emitAgentControl({request_id:controlled.requestId, can_stop:true});
  check(!stop.hidden && sel("#chat-send").hidden && stop.getClientRects().length, "replace send only for a registered automatic run");
  stop.focus(); stop.click(); stop.click();
  check(window.stopRequests.length === 1 && window.stopRequests[0].requestId === controlled.requestId &&
    stop.getAttribute("aria-disabled") === "true" && sel("#chat-stop-status").textContent.includes("正在停止"),
    "send one stop request for exactly the current run, with pending feedback");
  window.stopRequests.shift().reject("网络错误");
  await new Promise(resolve => setTimeout(resolve, 0));
  check(stop.getAttribute("aria-disabled") === "false" && sel("#chat-stop-status").textContent.includes("网络错误"),
    "keep the registered control usable after a failed stop request");
  stop.click();
  const acceptedStop = window.stopRequests.shift();
  window.emitAgentControl({request_id:controlled.requestId, can_stop:false});
  window.emitAgentControl({request_id:controlled.requestId, can_stop:true});
  check(stop.hidden && document.activeElement === input, "closing the stop window restores keyboard focus and ignores stale events");
  const stoppedStep = {id:4,source:"research",label:"读取文献摘要",state:"stopped",output:"已停止"};
  controlled.complete({request_id:controlled.requestId,user:controlled.question,action:"research",mode:"model",
    answer:"已停止调研，已取得的文献保存在来源中。", source_urls:["https://doi.org/10.1234/verified"],
    research_tool:{label:stoppedStep.label,status:"stopped"},execution_trace:{elapsed_ms:1800,steps:[completedQuery,stoppedStep]},
    agent_run:{iterations:2,max_iterations:8,tool_calls:2,stop_reason:"user_stopped"}});
  await new Promise(resolve => setTimeout(resolve, 0));
  acceptedStop.resolve(true);
  await new Promise(resolve => setTimeout(resolve, 0));
  const stoppedReceipt = findTurn(controlled.question)?.querySelector(".agent-run-receipt");
  check(stoppedReceipt?.textContent.includes("按要求停止") && stoppedReceipt.querySelector('[data-state="stopped"]') &&
    stoppedReceipt.querySelector('[data-state="succeeded"]') && stop.hidden && !sel("#chat-stop-status").textContent &&
    input.value === controlled.question && !input.readOnly, "keep completed work, distinguish stopped steps and preserve the interrupted draft");
  input.value = ""; input.dispatchEvent(new Event("input"));

  sel("#chat-templates-toggle").click();
  sel("#chat-add-examples-toggle").click();
  sel("#chat-templates [data-iterate]").click();
  check(!limit.value && sel("#chat-send").disabled && limit.placeholder === "6",
    "a new review uses the application default and requires a topic");
  input.value = ""; input.dispatchEvent(new Event("input"));
  sessionStorage.setItem("fixture.literatureTurns", JSON.stringify([...window.turns,
    {user:"PubMed检索：睡眠",mode:"local",action:"research",answer:"PubMed 文献检索\n未找到匹配题录。",
      execution_trace:{elapsed_ms:200,steps:[{id:1,label:"PubMed · 检索书目",source:"research",state:"no_results",output:"检索词 · 睡眠 → sleep\n未找到匹配题录。"}]}},
    {user:"没有保存检索词的旧问题",mode:"model",action:"research",answer:"文献工具没有返回匹配资料。",
      research_tool:{label:pubmedTool,status:"no_results"}},
    {user:"另一个书目工具",mode:"model",action:"research",answer:"文献工具没有返回匹配资料。",
      research_tool:{label:"Crossref",status:"no_results"}}]));
}

async function checkReopenedPubmedRetry() {
  const check = (ok, why) => { if (!ok) throw Error(why); };
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const log = document.querySelector("#chat-log");
  const input = document.querySelector("#chat-question");
  const rowFor = user => [...log.querySelectorAll(".chat-turn")].find(row => row.querySelector(".chat-user").textContent === user);
  const user = "旧记录里的肝癌检索";
  const original = window.turns.find(turn => turn.user === user);
  check(rowFor("接着查找睡眠研究").querySelector('.agent-run-receipt [data-state="stopped"]') &&
    document.querySelector("#chat-stop").hidden, "reopen a stopped receipt without reviving the live control");
  const before = JSON.stringify(original);
  const button = rowFor(user).querySelector(".pubmed-retry");
  check(button?.textContent.includes("重新检索 PubMed") && rowFor("PubMed检索：睡眠").querySelector(".pubmed-retry"),
    "reopening a legacy or explicit empty PubMed receipt offers a manual retry using its recorded query");
  check(!window.chatRequests.length && ["另一个书目工具","没有保存检索词的旧问题"].every(name => !rowFor(name).querySelector(".pubmed-retry")),
    "reopening history never dispatches a search or guesses missing tool queries");
  const draft = "调研文献：另外一个课题";
  input.value = draft;
  input.dispatchEvent(new Event("input"));
  button.click();
  button.click();
  await tick();
  check(window.chatRequests.length === 1, "repeated clicks start one request");
  const request = window.chatRequests.shift();
  check(request.question === "PubMed检索：肝癌" && request.sessionId === 1 &&
    request.projectPath === (history.state?.project?.path ?? null) &&
    /^[0-9a-f-]{36}$/i.test(request.requestId) && request.requestId !== original.request_id,
    "a fresh request in the active session uses the original empty PubMed step rather than an earlier hit");
  let blocked = false;
  try { await window.KagentChat.selectSession(null, 1); } catch { blocked = true; }
  check(blocked && input.value === draft, "during a retry, preserve the draft and prevent switching the target session");
  const hit = "PubMed 文献检索 · 共 1 条匹配，本次显示 1 条\n\n1. 肝癌题录\nPMID 36968098 · https://pubmed.ncbi.nlm.nih.gov/36968098/";
  request.complete({user:request.question,request_id:request.requestId,mode:"local",action:"research",answer:hit,
    execution_trace:{elapsed_ms:100,steps:[{id:99,source:"research",state:"succeeded",label:"PubMed · 检索书目",output:hit}]}});
  await tick();
  const hitRow = rowFor(request.question);
  check(hitRow?.querySelector(".doi-source")?.textContent === "36968098" && !hitRow.querySelector(".pubmed-retry") &&
    rowFor(user).querySelector('[data-state="no_results"]') && JSON.stringify(original) === before && input.value === draft,
    "append the fresh result and keep both the original receipt and the unsent draft");
  await window.KagentChat.selectSession(null, 1);
  button.click();
  await tick();
  check(!window.chatRequests.length && !log.querySelector(".pubmed-retry") && !log.textContent.includes("36968098") && input.value === "",
    "switching to a new session does not leak the retried result or draft");
  await window.KagentChat.selectSession(1, 2);
  check(rowFor(request.question)?.textContent.includes("36968098") && input.value === draft,
    "returning to the original session restores the hit, old receipt and ordinary draft");
}

function checkCitationRoundTrip(jump, reference) {
  const tools = document.getElementById("workspace-tools");
  const wasClosed = tools.hidden;
  jump.click();
  const focused = document.activeElement;
  let back;
  if (focused === reference) {
    back = reference.querySelector(".citation-return");
  } else {
    const exact = focused?.closest("#research-pane .research-citation");
    const title = reference.querySelector(".citation-title").textContent;
    if (exact?.dataset.citationNumber !== String(reference.value) || !exact.open || !exact.textContent.includes(title)) {
      throw Error("the citation focuses the exact source, in the bibliography or in Research");
    }
    back = [...exact.querySelectorAll("button")].find(button => button.textContent === "返回引用处");
  }
  back?.click();
  if (!back || document.activeElement !== jump) throw Error("return to the exact citation that was activated");
  if (wasClosed && !tools.hidden) document.getElementById("tools-close").click();
}

async function checkResearchAnswerLayout() {
  const check = (ok, why) => { if (!ok) throw Error(why); };
  const scopeHeading = "一般说明（本轮未读取主机数据）";
  const savedAnswer = scopeHeading + "\r\n**模型**可以用来描述细胞。";
  const savedDiscussion = {action:"discuss", mode:"model", answer:savedAnswer};
  const discussionBody = window.KagentAnswerView.render(savedDiscussion);
  const discussionProse = discussionBody.querySelector(".answer-prose");
  check(discussionProse.textContent === "模型可以用来描述细胞。" &&
    discussionProse.querySelector("strong")?.textContent === "模型" &&
    discussionProse.nextElementSibling?.textContent.includes("本轮未读取主机数据") &&
    savedDiscussion.answer === savedAnswer,
    "a saved model discussion leads with its Markdown and places the host scope below the reply");
  for (const other of [
    {...savedDiscussion, action:"research"},
    {...savedDiscussion, mode:"local"},
    {...savedDiscussion, agent_run:{stop_reason:"model_error"}},
    {...savedDiscussion, answer:scopeHeading + "是这里的字面示例。"},
  ]) {
    check(window.KagentAnswerView.render(other).querySelector(".answer-prose").textContent.startsWith(scopeHeading),
      "only the exact host heading on a model discussion moves out of the prose");
  }
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const input = document.querySelector("#chat-question");
  const user = "请整理肝癌文献的阅读顺序";
  const tool = "PubMed MCP · 查题录";
  const doi = "10.1038/516s1a";
  const pmid = "25470192";
  const title = "这批肝癌文献可以作为一份初步阅读地图。";
  const answer = [
    "科研回答 · " + tool + " · 文献证据综述", "", title, "",
    "**1. 疾病全貌：先明确研究对象。**《Liver cancer》的题名覆盖这一主题 [1]。", "",
    "## 下一步阅读", "", "- 阅读**摘要** [1]", "- 按研究人群筛选", "",
    "`[1]`、\\[1] 和 [99] 是格式示例。", "",
    "<img data-answer-fixture> [外部来源](https://example.invalid/read)", "",
    "来源", "", "[1] Liver cancer. · 题录", "PMID " + pmid + " · https://pubmed.ncbi.nlm.nih.gov/" + pmid + "/",
    "DOI：https://doi.org/" + doi,
  ].join("\n");
  input.value = user;
  input.dispatchEvent(new Event("input"));
  document.querySelector("#chat-form").requestSubmit();
  await tick();
  const request = window.chatRequests.shift();
  request.complete({user, answer, request_id:request.requestId, mode:"model", action:"research",
    source_urls:["https://pubmed.ncbi.nlm.nih.gov/" + pmid + "/", "https://doi.org/" + doi],
    research_tool:{label:tool, status:"succeeded"},
    execution_trace:{elapsed_ms:900, steps:[{id:1, source:"model", label:"整理科研答复", state:"succeeded", output:"**模型日志原文**"}]}});
  await tick();
  const locate = () => [...document.querySelectorAll("#chat-log .chat-turn")].find(row => row.querySelector(".chat-user").textContent === user);
  function verify(row) {
    const body = row?.querySelector(".answer-content");
    const prose = body?.querySelector(".answer-prose");
    check(prose && body.querySelector(".answer-provenance")?.textContent.includes("文献证据综述"),
      "the answer has a distinct provenance line and a readable body");
    check([...prose.querySelectorAll("p")].some(p => p.textContent === title) &&
      [...prose.querySelectorAll("strong,h2,h3,h4,h5,h6")].some(label => label.textContent.includes("先明确研究对象")) &&
      prose.querySelector("ul li strong")?.textContent === "摘要" &&
      !prose.textContent.includes("**") && !prose.textContent.includes("## ") &&
      [...prose.querySelectorAll("h2,h3,h4,h5,h6")].some(h => h.textContent === "下一步阅读") && prose.querySelectorAll("ul > li").length === 2,
      "Chinese paragraphs, bold numbered leads, headings and lists are rendered as semantic elements");
    check(!prose.querySelector("img, [data-answer-fixture], a[href^='https://example.invalid']") &&
      row.querySelector(".agent-trace-output")?.textContent === "**模型日志原文**",
      "model HTML and external links stay inert while the execution transcript retains its literal output");
    const reference = body.querySelector(".answer-sources ol > li");
    check(reference?.textContent.includes("Liver cancer.") && !prose.textContent.includes("PMID " + pmid) &&
      reference.querySelectorAll(".doi-source").length === 2, "PMID and DOI belong to the matching item in a separate bibliography");
    const jumps = prose.querySelectorAll(".citation-jump");
    check(jumps.length === 2 && jumps[1].closest("li") && jumps[0].title.includes("Liver cancer.") &&
      prose.querySelector("code")?.textContent === "[1]", "only matching prose and list citations navigate");
    for (const jump of jumps) checkCitationRoundTrip(jump, reference);
    const originalTheme = document.documentElement.dataset.theme;
    try {
      for (const theme of ["light", "dark"]) {
        document.documentElement.dataset.theme = theme;
        const rect = node => node.getBoundingClientRect();
        check(rect(prose).width > 0 && prose.scrollWidth <= prose.clientWidth + 1 && rect(reference).right <= rect(body).right + 1,
          "the reading column and references fit the current window in " + theme + " theme");
      }
    } finally {
      if (originalTheme === undefined) delete document.documentElement.dataset.theme;
      else document.documentElement.dataset.theme = originalTheme;
    }
    return reference;
  }
  const first = locate();
  const ref = verify(first);
  const rail = first.getBoundingClientRect();
  const composer = input.form.getBoundingClientRect();
  const log = first.parentElement;
  check(Math.abs(rail.left - composer.left) <= 1 && Math.abs(rail.right - composer.right) <= 1 &&
    log.scrollWidth <= log.clientWidth + 1,
    "a long answer shares the composer's centered column without making the transcript scroll sideways");
  for (const btn of ref.querySelectorAll(".doi-source")) btn.click();
  await tick();
  check(window.openedDois.at(-1) === doi && window.openedPmids.at(-1) === pmid, "the verified bibliography passes each exact identifier to its native opener");
  await window.KagentChat.selectSession(2, 1);
  await window.KagentChat.selectSession(1, 2);
  check(locate() !== first, "the saved answer is rendered from restored session data");
  verify(locate());
  check(window.turns.find(turn => turn.request_id === request.requestId)?.answer === answer, "layout changes preserve the original stored answer");

  input.value = "举例说明来源的保存格式";
  input.dispatchEvent(new Event("input"));
  document.querySelector("#chat-form").requestSubmit();
  await tick();
  const example = window.chatRequests.shift();
  const sample = "来源\n[1] Liver cancer. · 题录\nDOI：https://doi.org/" + doi;
  example.complete({user:example.question, request_id:example.requestId, mode:"model", action:"research",
    source_urls:["https://doi.org/" + doi], answer:["格式示例", "", "~~~text", sample, "~~~"].join("\n")});
  await tick();
  const exampleBody = document.querySelector("#chat-log .chat-turn:last-child .answer-content");
  check(exampleBody?.querySelector("pre code")?.textContent.trimEnd() === sample &&
    !exampleBody.querySelector(".answer-sources, .doi-source, button, a"),
    "a source heading and verified DOI inside a code fence remain literal text with no opener");
}

async function checkSourceRelations() {
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const relation = (seed, related, direction) => ({seed, related, direction});
  const seed = "https://doi.org/10.1234/origin";
  const related = "https://openalex.org/W12345";
  const literal = "发现途径：来源 [1] 的参考文献";
  function turn(user, edges, extra = "") {
    const answer = [
      "科研回答 · 引文追踪", "核对原始研究 [1]。", literal, "",
      "来源", "[1] " + user + "的原始研究 · 题录", "DOI：" + seed,
      "[2] 参考文献 · 题录", "来源链接：" + related, literal,
      "[3] 后续研究 · 题录", "索引元数据", extra,
    ].join("\n");
    return {user, answer, mode:"model", action:"research", evidence:[], source_urls:[seed, related],
      research_tool:{label:"OpenAlex", status:"succeeded", ...(edges ? {source_relations:edges} : {})}};
  }
  const edges = [relation(1, 2, "references"), relation(3, 2, "cited_by"),
    relation(1, 2, "references"), relation(2, 2, "references"), relation(9, 2, "references"),
    relation(1, 9, "references"), relation(1, 2, "unknown"), relation("1", 2, "references")];
  const rows = () => [...document.querySelectorAll("#chat-log .chat-turn")];
  function verify(row) {
    const items = row.querySelectorAll(".answer-sources li");
    const paths = items[1].querySelectorAll(".citation-relation button");
    check(paths.length === 2 && row.querySelectorAll(".citation-relation").length === 2 &&
      paths[0].textContent === "来源 [1] 的参考文献" && paths[1].textContent === "引用了来源 [3]",
      "each recorded edge gives its direction and seed, including a later-numbered seed");
    for (const [index, target] of [items[0], items[2]].entries()) {
      const link = paths[index];
      link.focus();
      check(document.activeElement === link && link.type === "button" && link.tabIndex === 0 &&
        link.getAttribute("aria-label").includes(target.querySelector(".citation-title").textContent),
        "the keyboard can reach each source relation by its descriptive name");
      link.click();
      check(document.activeElement === target, "the relation focuses the source within this answer");
      const back = target.querySelector(".citation-return");
      check(back?.textContent === "返回来源 [2]", "name the source where the reader came from");
      back.click();
      check(document.activeElement === link, "restore focus on the originating relation");
    }
    check([...items[1].querySelectorAll(".answer-source-info")].some(n => n.textContent === literal && !n.querySelector("button")),
      "paper metadata resembling a discovery note is rendered literally");
  }
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace();
    window.turns.push(turn("第一份书目", edges), turn("第二份书目", edges), turn("历史书目"),
      turn("重复编号", [relation(1, 2, "cited_by")], "[1] 重复条目 · 题录\n索引元数据"));
    await window.KagentChat.selectSession(1, 1);
    const initial = rows();
    verify(initial[0]);
    verify(initial[1]);
    check([initial[2], initial[3]].every(row => !row.querySelector(".citation-relation") &&
      row.querySelector(".answer-sources").textContent.includes(literal)),
      "legacy answers and ambiguous source numbers keep their readable bibliography");
    await window.KagentChat.selectSession(null, 1);
    check(rows().length === 0, "a new session has no source targets from the previous conversation");
    await window.KagentChat.selectSession(1, 2);
    check(rows()[0] !== initial[0], "restore the saved receipt with new DOM targets");
    verify(rows()[1]);
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
}

async function checkDatabaseSearchReceipt() {
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const search = (database, label, kind, status, pages_read, returned, added, reason) =>
    ({database, label, kind, status, pages_read, returned, added, reason});
  const turn = searches => ({user:"调研文献", answer:"OpenAlex 引文追踪 · Crossref", mode:"model", action:"research", evidence:[],
    research_tool:{label:"PubMed", status:"succeeded", database_searches:searches,
      source_providers:[{id:1,providers:["pubmed","openalex"]}]}});
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace();
    window.turns.push(turn([
      search("pubmed", "PubMed", "topic", "succeeded", 2, 10, 8),
      search("crossref", "Crossref", "topic", "failed", 0, 0, 0, "HTTP 429"),
      search("openalex", "OpenAlex", "citations", "succeeded", 1, 4, 2),
    ]), turn([
      search("openalex", "OpenAlex", "topic", "planned", 0, 0, 0, "本轮页数已用完"),
      search("crossref", "Crossref", "topic", "skipped", 0, 0, 0, "用户已关闭此库"),
    ]), turn([{...search("pubmed", "PubMed", "topic", "succeeded", 1, 3, 2), partial_history:true}]), turn(undefined));
    await window.KagentChat.selectSession(1, 1);
    const panels = [...document.querySelectorAll("#chat-log .database-searches")];
    check(panels.length === 3, "saved database search rows render without inferring counts from legacy evidence or answer text");
    const [topic, citations] = panels[0].querySelectorAll(".database-search-group");
    check(topic.innerText.includes("主题检索 · 1/2 库已返回") && citations.innerText.includes("引文追踪 · 1/1 库已返回"),
      "only confirmed pages count toward returned databases in each search kind");
    const [pubmed, failed] = topic.querySelectorAll("li");
    check(["PubMed", "已完成", "2 页", "返回 10 条", "去重新增 8 条"].every(text => pubmed.innerText.includes(text)),
      "the saved page, returned and newly admitted counts are independent");
    check(failed.innerText.includes("失败") && failed.innerText.includes("HTTP 429") && citations.innerText.includes("OpenAlex"),
      "failed search and separate citation traversal keep their provider and outcome");
    check(["待执行", "本轮页数已用完", "已跳过", "用户已关闭此库"].every(text => panels[1].innerText.includes(text)),
      "both planned and skipped searches explain why the database was not queried");
    check(panels[2].innerText.includes("统计从恢复检索起") && !panels[2].innerText.includes("库已返回"),
      "a resumed legacy search explains partial counts without claiming complete historical coverage");
    window.KagentLocale.setLanguage("en");
    check(topic.innerText.includes("Topic search") && citations.innerText.includes("Citation tracking") && pubmed.innerText.includes("8 new"),
      "search modes and database metrics translate when the language changes");
    for (const panel of panels) check(panel.scrollWidth <= panel.clientWidth + 1, "database search rows fit a narrow receipt");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
}

async function checkSourceProviders() {
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const pmid = "https://pubmed.ncbi.nlm.nih.gov/1234/";
  const doi = "https://doi.org/10.1234/shared";
  const base = {user:"调研肝癌文献", mode:"model", action:"research", evidence:[], source_urls:[pmid, doi],
    answer:["核对原始论文 [2]。", "来源", "[1] 首批论文", "PMID 1234 · " + pmid,
      "[2] 多来源收录的论文", "DOI：" + doi, "[3] 其他论文", "正文自述检索来源 · OpenAlex"].join("\n")};
  const providers = (id, ...providers) => ({id, providers});
  const turn = (entries, override = {}) => ({...base,
    research_tool:{label:"PubMed",status:"succeeded",source_providers:entries}, ...override});
  const list = row => [...row.querySelectorAll(".answer-sources li")];
  const label = item => item.querySelector(".retrieval-providers")?.textContent;
  const rows = () => [...document.querySelectorAll("#chat-log .chat-turn")];
  function verify(row) {
    const [first, shared, other] = list(row);
    check(label(first) === "检索来源 · PubMed" && label(shared) === "检索来源 · PubMed、OpenAlex" && !label(other),
      "only the host-recorded providers label each paper; duplicate providers appear once");
    const jump = row.querySelector(".answer-prose .citation-jump");
    jump.focus();
    check(document.activeElement === jump && !jump.getAttribute("aria-label").includes("检索来源"), "the citation retains the paper title");
    checkCitationRoundTrip(jump, shared);
    check(shared.querySelector(".doi-source") && !shared.querySelector(".retrieval-providers button"),
      "the inline bibliography keeps its DOI opener without extra tab stops");
    const badge = shared.querySelector(".retrieval-providers").getBoundingClientRect();
    const bounds = shared.getBoundingClientRect();
    check(badge.width > 0 && badge.left >= bounds.left - 1 && badge.right <= bounds.right + 1, "provider labels fit the narrow bibliography");
  }
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace();
    const crossref = {action:"literature_search", mode:"local",
      answer:"Crossref 书目检索 · 1 条结果\n1. 数据集研究\nDOI：" + doi};
    window.turns.push(turn([providers(2, "pubmed", "openalex", "pubmed"), providers(1, "pubmed")]),
      turn([providers(1, "crossref")], crossref),
      turn(undefined), turn([providers(1, "pubmed"), providers(1, "openalex"), providers("2", "pubmed"), providers(3, "bogus")]),
      turn([providers(1, "pubmed")], {answer:base.answer.replace("[2] 多来源", "[1] 多来源")}));
    await window.KagentChat.selectSession(1, 1);
    const [initial, direct, ...invalid] = rows();
    verify(initial);
    check(label(list(direct)[0]) === "检索来源 · Crossref", "the desktop's explicit Crossref bibliography uses the same host metadata");
    check(invalid.every(row => row.querySelector(".answer-sources") && !row.querySelector(".retrieval-providers")),
      "historical, ambiguous and malformed sources stay unlabelled even when their text or URLs name a provider");
    await window.KagentChat.selectSession(null, 1);
    await window.KagentChat.selectSession(1, 2);
    check(rows()[0] !== initial, "the session restored a new DOM");
    verify(rows()[0]);
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
}

async function checkSynthesisMaterials() {
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const material = (id, level, text_truncated = false) => ({id, level, text_truncated});
  const levels = ["摘要", "目录元数据", "题录", "摘要", "全文节选", "题录（未收录摘要）", "题录"];
  const sourceTitle = number => `Article ${number} · ${levels[number - 1]}`;
  const detail = "送入综述 · 伪造的题录附注";
  function answer(count) {
    const numbers = Array.from({length:count}, (_, index) => index + 1);
    return ["科研回答 · PubMed", `证据见 ${numbers.map(number => `[${number}]`).join("、")}。`, "来源",
      ...numbers.flatMap(number => [`[${number}] ${sourceTitle(number)}`, detail])].join("\n");
  }
  const base = {
    user:"调研肝癌文献", mode:"model", action:"research", evidence:[],
    source_urls:["https://pubmed.ncbi.nlm.nih.gov/1/"],
    answer:answer(levels.length),
  };
  const selected = [material(4, "摘要", true), material(7, "题录")];
  function turn(entries, changes = {}) {
    return {...base, research_tool:{label:"PubMed", status:"succeeded", synthesis_sources:entries}, ...changes};
  }
  const rows = () => [...document.querySelectorAll("#chat-log .chat-turn")];
  const section = row => row.querySelector(".answer-sources");
  const visibleSources = row => [...section(row).querySelectorAll("li .citation-title")]
    .filter(title => title.getClientRects().length).map(title => title.closest("li"));
  const visibleNumbers = row => visibleSources(row).map(item => item.value).join(",");
  function jumpTo(row, number) {
    const jump = [...row.querySelectorAll(".answer-prose .citation-jump")].find(button => button.textContent === `[${number}]`);
    check(jump, `citation [${number}] still matches the full bibliography`);
    jump.click();
    return jump;
  }
  function verifyInlineMaterials(row, labels) {
    const sidebar = window.KagentResearchSidebar;
    const showCitation = sidebar.showCitation;
    sidebar.showCitation = () => false;
    try {
      for (const [index, label] of labels.entries()) {
        const number = index + 1;
        const jump = number > 3 ? jumpTo(row, number) : null;
        const item = visibleSources(row).find(source => source.value === number);
        check(item?.querySelector(".synthesis-material")?.textContent === label &&
          item.querySelector(".answer-source-info")?.textContent === detail,
          `source [${number}] preserves its synthesis label and literal metadata`);
        if (!jump) continue;
        check(document.activeElement === item && visibleNumbers(row) === `1,2,3,${number}`,
          `without Research, only cited source [${number}] is revealed and focused inline`);
        item.querySelector(".citation-return").click();
        check(document.activeElement === jump && visibleNumbers(row) === "1,2,3",
          "return focuses the exact citation and collapses the temporary source row");
      }
    } finally {
      sidebar.showCitation = showCitation;
    }
  }
  function verify(row) {
    const list = section(row);
    check(list.querySelector(".synthesis-summary")?.textContent === "已收录 7 条来源，其中 2 条已送入本次综述。", "coverage uses the complete bibliography");
    check(visibleNumbers(row) === "1,2,3" && visibleSources(row).every(item => item.querySelector(".citation-title").textContent === sourceTitle(item.value)),
      "the inline bibliography previews only the first three sources in order");
    const more = list.querySelector(".answer-source-more");
    check(more?.getClientRects().length && more.textContent.trim() === "等" &&
      !more.closest("button, a, [role=button], [role=link]") && !more.querySelector("button, a, [tabindex]") && more.tabIndex < 0,
      "omitted supplemental sources are indicated by plain, noninteractive text");
    const jump = jumpTo(row, 4);
    const evidence = document.getElementById("research-evidence");
    const focused = document.activeElement.closest(".research-citation");
    check(evidence.contains(focused) && focused.dataset.citationNumber === "4" && focused.open &&
      focused.querySelector("summary").textContent === `[4] ${sourceTitle(4)}` &&
      [...evidence.querySelectorAll('[data-citation-number="7"] summary')].some(summary => summary.textContent === `[7] ${sourceTitle(7)}`),
      "late citations open the exact source in Research and the last cited record is still indexed");
    [...focused.querySelectorAll("button")].find(button => button.textContent === "返回引用处").click();
    check(document.activeElement === jump && visibleNumbers(row) === "1,2,3",
      "returning from Research leaves the supplemental list abbreviated");
    const tools = document.getElementById("workspace-tools");
    if (!tools.hidden) document.getElementById("tools-close").click();
    verifyInlineMaterials(row, ["仅收录", "仅收录", "仅收录", "送入综述 · 摘要节选", "仅收录", "仅收录", "送入综述 · 题录"]);
  }
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace();
    window.turns.push(turn(selected), turn(levels.map((level, i) => material(i + 1, level))), turn([]),
      turn(undefined), turn(selected, {action:"job_report"}), turn([material(8, "摘要")]),
      turn([selected[0], selected[0]]), turn([material(1, "invalid level")]), turn([material(1, "摘要", "true")]),
      turn(selected, {answer:base.answer + "\n[1] 重复编号\n题录数据"}),
      turn(undefined, {agent_run:{iterations:1,max_iterations:10,tool_calls:1,stop_reason:"insufficient_evidence"}}));
    window.turns.push(turn(undefined, {user:"恰好三条补充来源",answer:answer(3)}),
      turn(undefined, {user:"直接检索结果",mode:"local",action:"literature_search",answer:[
        "PubMed 文献检索 · 共 4 条匹配，本次显示 4 条",
        ...[1, 2, 3, 4].flatMap(number => [`${number}. ${sourceTitle(number)}`, "索引元数据"]),
      ].join("\n")}));
    await window.KagentChat.selectSession(1, 1);
    const initial = rows();
    verify(initial[0]);
    verifyInlineMaterials(initial[1], levels.map(level => "送入综述 · " + level));
    check(initial[2].querySelector(".synthesis-summary")?.textContent.includes("其中 0 条"),
      "the synthesis count still records an empty evidence window");
    verifyInlineMaterials(initial[2], levels.map(() => "仅收录"));
    check(visibleNumbers(initial.at(-2)) === "1,2,3" && !section(initial.at(-2)).querySelector(".answer-source-more"),
      "exactly three supplemental sources have no omission marker");
    check(visibleNumbers(initial.at(-1)) === "1,2,3,4" && !section(initial.at(-1)).querySelector(".answer-source-more"),
      "a direct search listing keeps all its displayed results");
    check(initial.slice(3).every(row => row.querySelector(".answer-sources") && !row.querySelector(".synthesis-summary, .synthesis-material")),
      "missing, non-research and malformed windows add no claims about synthesis");
    check(initial.at(-3).querySelector(".agent-trace-message")?.textContent === "可用于综述的证据不足",
      "the saved run explains why its collected records could not support a findings summary");
    await window.KagentChat.selectSession(null, 1);
    await window.KagentChat.selectSession(1, 2);
    check(rows()[0] !== initial[0], "restore the stored answer into a new DOM");
    verify(rows()[0]);
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
}

async function checkCrossrefSynthesisMaterials() {
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const urls = [1, 2, 3].map(id => "https://doi.org/10.1234/paper-" + id);
  const records = urls.map((url, i) => `第 ${i + 1} 项研究\n作者与年份\nDOI：${url}`);
  const review = {
    action:"literature_search", user:"调研文献：图像分类", mode:"model", evidence:[], source_urls:urls,
    answer:["本次综述依据 [2]。", "Crossref 书目来源", ...records.map((r,i) => `[${i + 1}] ${r}`)].join("\n\n"),
    research_tool:{label:"Crossref", status:"succeeded", synthesis_sources:[
      {id:2, level:"题录", text_truncated:true}, {id:3, level:"题录", text_truncated:false},
    ]},
  };
  const direct = {...review, user:"检索文献：图像分类", mode:"local",
    answer:["Crossref 书目检索 · 3 条结果", ...records.map((r,i) => `${i + 1}. ${r}`)].join("\n\n")};
  const rows = () => [...document.querySelectorAll("#chat-log .chat-turn")];
  function verify(row) {
    const sources = row.querySelector(".answer-sources");
    const items = sources.querySelectorAll("li");
    check(sources.querySelector(".synthesis-summary")?.textContent.includes("3 条来源，其中 2 条") &&
      [...items].map(n => n.querySelector(".synthesis-material")?.textContent).join("|") === "仅收录|送入综述 · 题录（已截短）|送入综述 · 题录",
      "a Crossref review shows the bounded final input and distinguishes a shortened citation from a complete one");
    const jump = row.querySelector(".answer-prose .citation-jump");
    checkCitationRoundTrip(jump, items[1]);
    check(items[1].querySelector(".doi-source")?.textContent.includes("paper-2"),
      "the inline bibliography retains the correct Crossref entry's verified DOI link");
  }
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace();
    window.turns.push(review, {...review, research_tool:{label:"Crossref", status:"succeeded"}},
      {...direct, research_tool:null}, direct, {...review, mode:"local"});
    await window.KagentChat.selectSession(1, 1);
    verify(rows()[0]);
    check(rows().slice(1).every(row => row.querySelectorAll(".answer-sources li").length === 3 &&
      !row.querySelector(".synthesis-summary, .synthesis-material")),
      "direct listings, historical reviews and local receipts present their original sources without model evidence labels");
    await window.KagentChat.selectSession(null, 1);
    await window.KagentChat.selectSession(1, 2);
    verify(rows()[0]);
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
}

async function checkAbstractReading() {
  const check = (ok, why) => { if (!ok) throw Error(why); };
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const rows = () => [...document.querySelectorAll("#chat-log .chat-turn")];
  const readers = row => [...row.querySelectorAll(".source-read-abstract")];
  const input = document.getElementById("chat-question");
  const a = {name:"A", path:"C:\\study-A"}, b = {name:"B", path:"C:\\study-B"};
  function turn(name, pmid, scope = a.path) {
    return {
      user:name, mode:"model", action:"research", request_id:crypto.randomUUID(),
      answer:["科研回答 · PubMed", "见 [2]。", "来源", "[1] 第一篇", "PMID 888 · https://pubmed.ncbi.nlm.nih.gov/888/",
        "[2] " + name, "PMID " + pmid + " · https://pubmed.ncbi.nlm.nih.gov/" + pmid + "/"].join("\n"),
      evidence:[], source_urls:["https://pubmed.ncbi.nlm.nih.gov/888/", "https://pubmed.ncbi.nlm.nih.gov/" + pmid + "/"],
      research_tool:{label:"PubMed", status:"succeeded", pubmed_bibliography:{project:scope,sources:[{id:2,pmid}]}},
    };
  }
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(a);
    const first = turn("首份肝癌书目", "1234"), second = turn("另一份文献书目", "5678");
    const legacy = turn("旧回执", "9012");
    delete legacy.research_tool.pubmed_bibliography;
    const ambiguous = turn("同号来源", "7777");
    ambiguous.answer = ambiguous.answer.replace("[1] 第一篇", "[2] 第一篇");
    const malformed = turn("缺少项目绑定", "2222");
    delete malformed.research_tool.pubmed_bibliography.project;
    const duplicate = turn("重复的宿主编号", "3333");
    duplicate.research_tool.pubmed_bibliography.sources.push({id:2,pmid:"4444"});
    const invalidPmid = turn("格式不完整的 PMID", "12");
    invalidPmid.research_tool.pubmed_bibliography.sources[0].pmid = "12e4";
    const withoutId = {...first, request_id:"not-a-receipt"};
    const unscoped = turn("未选项目时保存的书目", "4321", null);
    window.turns.push(first, second, unscoped, legacy, ambiguous, malformed, duplicate, invalidPmid, withoutId, {...first, mode:"replay"});
    await window.KagentChat.selectSession(1, 1);
    const [older, newer, noProject, ...invalid] = rows();
    const [button] = readers(older), [other] = readers(newer);
    check(button?.textContent === "读摘要" && other && readers(older).length === 1 &&
      button.closest("li").value === 2 && button.getAttribute("aria-label").includes("第 2 篇"),
      "show a keyboard-accessible abstract action only beside the host-indexed source in each answer");
    check(invalid.every(row => !readers(row).length), "legacy, ambiguous, malformed and replay receipts have no reading action");
    window.KagentNavigation.openWorkspace(null);
    check(readers(noProject).length === 1 && !readers(noProject)[0].hidden && button.hidden, "an explicitly unscoped bibliography works in the project-free workspace");
    window.KagentNavigation.openWorkspace(b);
    button.click();
    check(button.hidden && !window.chatRequests.length, "the origin project is required even with a valid visible PMID");
    window.KagentNavigation.openWorkspace(a);
    input.value = "给以后用的草稿";
    input.dispatchEvent(new Event("input"));
    button.focus();
    check(document.activeElement === button && !button.disabled && !button.hidden, "the local model can read the original PubMed abstract");
    button.click(); other.click(); button.click();
    await tick();
    const request = window.chatRequests.shift();
    check(request?.question === "读第 2 篇的摘要" && request.readFrom === first.request_id && request.continueFrom === undefined &&
      request.pmid === undefined && request.requestId !== first.request_id && request.modelSelection.provider === "local" &&
      request.projectPath === a.path && !window.chatRequests.length && other.disabled, "bound reading uses the chosen historical receipt and the normal chat route");
    request.reject("回复传回时中断");
    await tick();
    check(!button.disabled && input.value === "给以后用的草稿", "an interrupted read preserves the draft and offers retry");
    button.click();
    await tick();
    const retry = window.chatRequests.shift();
    check(retry.readFrom === request.readFrom && retry.requestId === request.requestId, "retry both the same request and its origin");
    retry.complete({mode:"local", action:"research", user:request.question, answer:"已读首份书目的第 2 篇。", request_id:retry.requestId});
    await tick();
    check(input.value === "给以后用的草稿" && rows().at(-1).textContent.includes("已读首份书目"), "the result arrives as a chat answer");
    await window.KagentChat.selectSession(null, 1);
    button.click();
    check(!window.chatRequests.length && !readers(document).length, "detached controls cannot dispatch into another session");
    await window.KagentChat.selectSession(1, 2);
    await window.KagentModels.configure({provider:"deepseek",model:"deepseek-chat"});
    await tick();
    readers(rows()[1])[0].click();
    await tick();
    const next = window.chatRequests.shift();
    check(next?.readFrom === second.request_id && next.modelSelection.model === "deepseek-chat" &&
      next.requestId !== request.requestId, "a reopened book keeps its own actionable numbering in model mode");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
}

async function checkResearchContinuation() {
  const check = (ok, why) => { if (!ok) throw Error(why); };
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const sel = selector => document.querySelector(selector);
  const input = sel("#chat-question");
  const control = () => sel("#chat-log .research-continue");
  const a = {name:"A", path:"C:\\study-A"}, b = {name:"B", path:"C:\\study-B"};
  const turn = (user, flag, project) => ({
    user, answer:"文献来源中有可以继续检索的字样。", mode:"model", action:"research",
    request_id:crypto.randomUUID(), research_tool:{label:"PubMed MCP · 查题录", status:"succeeded", can_continue:flag, continuation_project:project},
  });
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(a);
    const first = turn("旧的可续查题录", true, a.path);
    const last = {...turn("最近的题录", true, a.path), continuation_intent:"review_abstracts"};
    window.turns.push(first, last);
    await window.KagentChat.selectSession(1, 1);
    check(control()?.hidden, "a local model has no automatic continuation action");
    await window.KagentModels.configure({provider:"deepseek",model:"deepseek-chat"});
    await tick();
    const button = control();
    check(!button.hidden && !button.disabled && button.textContent === "继续核对摘要" && button.title.includes("已收录文献的摘要") &&
      document.querySelectorAll(".research-continue").length === 1 &&
      button.closest(".chat-turn").querySelector(".chat-user").textContent === last.user, "the latest resumable receipt names its saved abstract review");
    window.KagentLocale.setLanguage("en");
    check(button.textContent === "Continue Abstract Review" && button.title.includes("abstracts"), "the abstract action and description translate together");
    window.KagentLocale.setLanguage("zh-CN");
    window.KagentNavigation.openWorkspace(b);
    button.click();
    check(button.hidden && !window.chatRequests.length, "a different project cannot reuse the old search");
    window.KagentNavigation.openWorkspace(a);
    input.value = "保留这份未发送的草稿";
    input.dispatchEvent(new Event("input"));
    button.focus();
    check(document.activeElement === button && !button.hidden, "continuation is keyboard reachable on the original project");
    button.click();
    button.click();
    await tick();
    check(window.chatRequests.length === 1 && button.disabled, "a double activation starts one normal chat turn");
    const request = window.chatRequests.shift();
    check(request.question === "继续检索" && request.continueFrom === last.request_id && request.requestId !== last.request_id && request.projectPath === a.path &&
      request.sessionId === 1 && request.modelSelection.model === "deepseek-chat", "use the active session, model and a fresh request ID");
    let blocked = false;
    try { await window.KagentChat.selectSession(null, 1); } catch { blocked = true; }
    check(blocked, "the active session cannot change while continuing");
    request.reject("答复回传中断");
    await tick();
    check(!button.disabled && input.value === "保留这份未发送的草稿", "a failed continuation can be retried from the original receipt");
    button.click();
    await tick();
    const retry = window.chatRequests.shift();
    check(retry.requestId === request.requestId && retry.continueFrom === request.continueFrom,
      "a lost reply retries the same request against the same originating search");
    const exhausted = turn(request.question, false, a.path);
    retry.complete({...exhausted, request_id:request.requestId});
    await tick();
    button.click();
    check(!control() && !window.chatRequests.length && input.value === "保留这份未发送的草稿",
      "an exhausted response removes the old control and preserves the ordinary draft");
    window.turns.push({...turn("可续查的已保存记录", true, a.path), continuation_intent:"search"});
    await window.KagentChat.selectSession(1, 1);
    const original = control();
    await window.KagentChat.selectSession(null, 1);
    original.click();
    check(!control() && !window.chatRequests.length, "a stale action cannot dispatch from another session");
    await window.KagentChat.selectSession(1, 2);
    check(control()?.textContent === "继续检索" && !control().hidden && control() !== original && !window.chatRequests.length,
      "restore the saved search action without sending a search on reopen");
    for (const intent of [undefined, "future_operation"]) {
      window.turns.push({...first, request_id:crypto.randomUUID(), continuation_intent:intent});
      await window.KagentChat.selectSession(1, 1);
      check(control()?.textContent === "继续调研", "a missing or unknown intent does not promise another database search");
      window.KagentLocale.setLanguage("en");
      check(control().textContent === "Continue Research", "the generic action is also localized");
      window.KagentLocale.setLanguage("zh-CN");
    }
    for (const latest of [turn("旧回执", undefined, a.path), turn("伪造的输入", "true", a.path),
      {...turn("本轮已完成整理", false, a.path), continuation_intent:"synthesize"},
      {...last, action:"job_report"}, {...last, mode:"replay"}, {...last, request_id:undefined}, {...last, request_id:"旧问题"}]) {
      window.turns.push(latest);
      await window.KagentChat.selectSession(1, 1);
      check(!control(), "missing metadata, external prose and unrelated turns cannot activate continuation");
    }
    window.turns.push({...last, mode:"local", user:"继续", agent_run:{iterations:0, stop_reason:"user_stopped"},
      research_tool:{...last.research_tool, status:"stopped"}});
    await window.KagentChat.selectSession(1, 1);
    check(control() && !control().hidden && !control().disabled &&
      control().closest(".chat-turn").textContent.includes("按要求停止"),
      "a checkpoint stopped during retrieval before its first model call remains resumable with the current model");
    const saved = {...turn("调研肝癌研究进展", true, a.path), continuation_intent:"synthesize", source_urls:["https://pubmed.ncbi.nlm.nih.gov/101/"],
      agent_run:{iterations:2, tool_calls:1, stop_reason:"checkpoint"}};
    window.turns.push(saved);
    await window.KagentChat.selectSession(2, 1);
    await window.KagentChat.selectSession(1, 2);
    const restored = control()?.closest(".chat-turn");
    check(restored && !control().hidden && !control().disabled && control().textContent === "整理调研结果" &&
      control().title.includes("已收录的文献") &&
      restored.querySelector(".agent-trace-message")?.textContent === "已保存检索进度",
      "the reopened checkpoint names its saved progress and offers a continuation action");
    check(!restored.querySelector(".literature-summary-card"),
      "a checkpoint without a delivered synthesis does not offer a finished summary document");
    window.KagentLocale.setLanguage("en");
    check(restored.querySelector(".agent-trace-message").textContent === "Search progress saved" &&
      control().textContent === "Prepare Research Summary" && control().title.includes("papers already collected"),
      "the saved progress, visible synthesis action and accessible description switch languages together");
    control().focus();
    control().click();
    control().click();
    await tick();
    const synthesis = window.chatRequests.shift();
    check(synthesis?.question === "继续检索" && synthesis.continueFrom === saved.request_id &&
      synthesis.sessionId === 1 && synthesis.projectPath === a.path && !window.chatRequests.length,
      "the English synthesis action resumes the exact saved receipt once through the same backend command");
    synthesis.complete({...turn(synthesis.question, false, a.path), request_id:synthesis.requestId});
    await tick();
    window.KagentLocale.setLanguage("zh-CN");
    window.turns.push({...turn("PubMed检索：肝癌", undefined, a.path), mode:"local"});
    await window.KagentChat.selectSession(1, 1);
    check(!control(), "a simple local search with no saved continuation does not show the automatic action");
    input.value = "继续";
    input.dispatchEvent(new Event("input"));
    sel("#chat-send").click();
    await tick();
    const typed = window.chatRequests.shift();
    check(typed.question === "继续" && typed.continueFrom === undefined, "typed follow-ups use the normal unbound chat route");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
}

async function checkSidebar() {
  const check = (value, message) => { if (!value) throw Error(message); };
  const select = selector => document.querySelector(selector);
  const settle = () => new Promise(resolve => setTimeout(resolve, 0));
  const button = section => select(`button[data-library="${section}"]`);
  const dialog = select("#workspace-library");
  const body = select("#library-body");
  const open = async section => {
    button(section).click();
    await settle();
    check(dialog.open && select("#library-heading").textContent.trim(), "sidebar opens the " + section + " panel");
  };
  const close = () => { if (dialog.open) select("#library-close").click(); };
  const left = select("#chat-dock").getBoundingClientRect().left;
  for (const control of [button("sessions"), button("mcp"), button("skills"), button("settings"), select("#projects-back")]) {
    check(control, "all sidebar destinations exist");
    const box = control.getBoundingClientRect();
    check(box.width > 0 && box.height > 0 && box.left >= 0 && box.top >= 0 &&
      box.bottom <= innerHeight + 1 && box.right <= left + 1 &&
      control.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2)),
      "sidebar destination remains visible and clickable to the left of the workspace: " + control.textContent.trim());
  }
  const projectPath = history.state.project.path;
  const sidebarExtensions = select(".sidebar-extensions");
  check(sidebarExtensions.children.length === 2 && !sidebarExtensions.querySelector(".sidebar-preview") &&
    ["mcp", "skills"].every(section => {
      const control = button(section);
      const count = select("#sidebar-" + section + "-count");
      const bounds = count.getBoundingClientRect();
      return control.parentElement === sidebarExtensions && bounds.width > 0 && bounds.height > 0 &&
        getComputedStyle(count).visibility === "visible" &&
        control.textContent.replace(/\s/g, "") === (section === "mcp" ? "MCP" : "技能") + count.textContent;
    }), "MCP and Skills show each localized label and its visible count in the tools group");
  for (const [section, entry] of [["skills", "paper-review"], ["mcp", "lab-index"]]) {
    await open(section);
    check(body.textContent.includes(entry) && window.extensionQueries.at(-1) === projectPath,
      section + " shows the inventory of the selected project");
    close();
  }
  const oldInventory = window.extensions;
  const skillDescription = oldInventory.skill_details[0].description;
  const settingsSkills = select("#extensions-skills-list");
  const relativeSkillPath = ".agents/skills/paper-review/SKILL.md";
  await open("skills");
  check([body, settingsSkills].every(area => area.textContent.includes(skillDescription) &&
    [...area.querySelectorAll("code")].some(code => code.textContent === relativeSkillPath) &&
    !area.querySelector("[data-skill-fixture]")), "project skill description and source are rendered as text in both views");
  const originalSkillCount = select("#sidebar-skills-count").textContent;
  window.extensions = {...oldInventory, skill_details:[
    {name:"paper-review", description:null, issue:"项目技能缺少有效说明"},
  ]};
  await window.KagentExtensions.refresh();
  check([body, settingsSkills].every(area => area.textContent.includes("项目技能缺少有效说明") &&
    !area.textContent.includes(skillDescription)) && select("#sidebar-skills-count").textContent === originalSkillCount &&
    body.querySelector('[data-command="论文精读"]'),
    "a metadata-only refresh displays the individual issue and preserves the count and built-in actions");
  window.extensions = {...oldInventory, skills:[], skills_error:"无法读取 Skills 目录", skill_details:[]};
  await window.KagentExtensions.refresh();
  check([body, settingsSkills].every(area => area.textContent.includes("项目技能缺少有效说明")) &&
    select("#sidebar-skills-count").textContent === "!", "a whole scan error preserves the last known skill details");
  window.extensions = {skills:["paper-review"], mcp:["lab-index"], skills_error:null, mcp_error:null};
  await window.KagentExtensions.refresh();
  check([body, settingsSkills].every(area => area.textContent.includes(relativeSkillPath)) &&
    select("#sidebar-skills-count").textContent === originalSkillCount,
    "an older inventory response with only names still lists project skills");
  close();
  window.extensions = oldInventory;
  const composer = select("#chat-question");
  composer.value = "已有论文段落";
  await open("skills");
  body.querySelector('[data-command="论文对读"]').click();
  check(!dialog.open && composer.value === "论文对读：已有论文段落\n\n---\n", "comparison prepares two inputs without losing the existing draft");
  composer.value = "只纳入随机试验。";
  await open("skills");
  body.querySelector('[data-command="论文筛选"]').click();
  check(!dialog.open && composer.value === "论文筛选：只纳入随机试验。\n\n---\n",
    "screening keeps drafted criteria and leaves a separate slot for the paper");
  await open("mcp");
  composer.value = "12345678";
  body.querySelector('[data-command="PubMed摘要"]').click();
  check(composer.value === "PubMed摘要：12345678" && !dialog.open, "PubMed action prepares a PMID query for review");
  window.extensions = {skills:["paper-review"], mcp:[], skills_error:null, mcp_error:"MCP 配置读取失败"};
  await open("mcp");
  check(body.textContent.includes(window.extensions.mcp_error) && body.textContent.includes("lab-index") &&
    body.textContent.includes("上次成功") && select("#sidebar-mcp-count").textContent === "!",
    "a broken MCP file marks the last known inventory and displays its diagnostic");
  close();
  await open("skills");
  check(body.textContent.includes("paper-review") && !body.textContent.includes(window.extensions.mcp_error),
    "independent skill discovery stays available after an MCP read failure");
  close();
  const settingsMcp = select("#extensions-mcp-list");
  window.extensions = {
    ...oldInventory, mcp:["lab-index", "wisp-study"],
    wisp_mounted:false, wisp_error:"请设置 WispStudy CLI 路径。",
  };
  await open("mcp");
  check([body, settingsMcp].every(area => area.textContent.includes(window.extensions.wisp_error)),
    "both MCP views explain why the configured WispStudy mount is unavailable");
  window.extensions = {...window.extensions, wisp_mounted:true, wisp_error:null};
  await window.KagentExtensions.refresh();
  check([body, settingsMcp].every(area => area.textContent.includes("WispStudy 本地文献库可按需调用") &&
    !area.textContent.includes("请设置 WispStudy CLI 路径")),
    "a status-only refresh makes the same mount ready in both MCP views");
  close();
  window.extensions = oldInventory;
  await window.KagentExtensions.refresh();
  const draft = select("#chat-question");
  draft.value = "接着核对实验";
  draft.dispatchEvent(new Event("input", {bubbles:true}));
  const openSettings = async () => {
    button("settings").click();
    await settle();
    check(select("#workspace-settings").open, "open the full settings view");
  };
  await openSettings();
  select('[data-settings-tab="mcp"]').click(); await settle();
  const pubmed = select("#extension-pubmed");
  const datacite = select("#extension-datacite");
  const zenodo = select("#extension-zenodo");
  const mcpQuery = select("#extensions-mcp-query");
  const mcpScope = select("#extensions-mcp-scope");
  const setFilter = (input, value, eventName) => {
    input.value = value;
    input.dispatchEvent(new Event(eventName, {bubbles:true}));
  };
  setFilter(mcpQuery, "医学", "input");
  check(pubmed.getClientRects().length && !zenodo.getClientRects().length &&
    select("#extensions-mcp-matches").textContent === "匹配 1 项" &&
    select("#sidebar-mcp-count").textContent === "14", "search descriptions without changing mounted services");
  setFilter(mcpQuery, "unknown-fixture", "input");
  check(select("#extensions-mcp-matches").textContent === "没有匹配项", "report an empty service filter");
  mcpQuery.focus();
  mcpQuery.dispatchEvent(new KeyboardEvent("keydown", {key:"Escape", bubbles:true, cancelable:true}));
  check(!mcpQuery.value && document.activeElement === mcpQuery && select("#workspace-settings").open,
    "Escape clears the inventory query and keeps keyboard focus in settings");
  check(datacite.checked && zenodo.checked && select("#extension-geo").checked && select("#sidebar-mcp-count").textContent === "14",
    "each mounted scientific MCP has its own default-enabled toggle");
  datacite.click(); await settle();
  check(!datacite.checked && zenodo.checked && select("#sidebar-mcp-count").textContent === "13",
    "disabling one scientific source keeps other sources active");
  setFilter(mcpScope, "disabled", "change");
  check(datacite.getClientRects().length && !zenodo.getClientRects().length &&
    select("#extensions-mcp-matches").textContent === "匹配 1 项", "show only disabled global services");
  datacite.focus();
  datacite.click(); await settle();
  check(select("#extensions-mcp-matches").textContent === "没有匹配项" && document.activeElement === mcpScope,
    "reconcile the visible filter and keyboard focus when a toggle leaves the filtered list");
  setFilter(mcpScope, "all", "change");
  select('[data-settings-tab="skills"]').click(); await settle();
  const skillsQuery = select("#extensions-skills-query");
  setFilter(skillsQuery, skillDescription.toUpperCase(), "input");
  check(select("#extensions-skills-matches").textContent === "匹配 1 项" &&
    !select("#extensions-skills-project").hidden && select("#extensions-skills-global").hidden,
    "include project skill descriptions in the independent skills filter");
  setFilter(skillsQuery, "", "input");
  select('[data-settings-tab="mcp"]').click(); await settle();
  window.extensionWrite = () => Promise.reject("磁盘写入失败");
  pubmed.click(); await settle();
  check(pubmed.checked && select("#extensions-mcp-preference-error").textContent.includes("磁盘写入失败") &&
    select("#extensions-skills-preference-error").hidden && select("#sidebar-mcp-count").textContent === "14",
    "a failed global write restores the saved checkbox and sidebar and reports the error on its own page");
  let finishWrite;
  window.extensionWrite = () => new Promise(resolve => {finishWrite = resolve;});
  pubmed.click(); await settle();
  select('[data-settings-tab="skills"]').click();
  select("#settings-back").click();
  finishWrite(); await settle();
  window.extensionWrite = null;
  await open("mcp");
  check(!body.querySelector("[data-command]") && body.textContent.includes("lab-index") &&
    select("#sidebar-mcp-count").textContent === "13" && body.textContent.includes("DataCite"),
    "a write finishing after switching tabs and closing settings updates only the matching built-in");
  close();
  await open("skills");
  check(!body.querySelector('[data-command="方法审读"]') && body.querySelector('[data-command="论文对读"]') &&
    body.textContent.includes("paper-review") && select("#sidebar-skills-count").textContent === "6",
    "disabled skills are removed from the available actions and counts while project skills remain listed");
  close();
  await openSettings();
  select('[data-settings-tab="mcp"]').click(); await settle();
  pubmed.click(); await settle();
  const refresh = select("#extensions-refresh");
  const automatic = select("#extensions-auto");
  check(automatic.checked && select("#extensions-project").textContent === projectPath &&
    select("#extensions-skills-list").textContent.includes(".agents/skills/paper-review/SKILL.md") &&
    select("#extensions-mcp-list").textContent.includes("lab-index") &&
    select("#extensions-mcp-error").hidden, "settings inventory recovers and shows source paths");
  setFilter(mcpScope, "project", "change");
  setFilter(mcpQuery, "HOT-ADDED", "input");
  window.extensions = {...oldInventory, mcp:["lab-index", "hot-added"]};
  const autoDeadline = Date.now() + 7500;
  while (select("#sidebar-mcp-count").textContent !== "15" && Date.now() < autoDeadline) {
    await new Promise(resolve => setTimeout(resolve, 30));
  }
  check(select("#extensions-mcp-list").textContent.includes("hot-added") &&
    select("#sidebar-mcp-count").textContent === "15" &&
    select("#extensions-checked").textContent.includes("最近检查"), "periodic scan updates both views without reopening");
  check(select("#extensions-mcp-matches").textContent === "匹配 1 项" &&
    select('#extensions-mcp-list [data-extension-name="hot-added"]').getClientRects().length &&
    !pubmed.getClientRects().length, "asynchronous project discovery reapplies the current scope and query");
  setFilter(mcpQuery, "", "input");
  setFilter(mcpScope, "all", "change");
  automatic.click();
  check(localStorage.getItem("kagent.preferences.extensionAutoRefresh") === "off", "persist the refresh preference");
  window.extensions = {...oldInventory, mcp:[], mcp_error:"配置损坏", skills:["new-skill"]};
  refresh.click(); await settle();
  check(select("#extensions-mcp-list").textContent.includes("hot-added") &&
    select("#extensions-mcp-error").textContent.includes("上次成功") &&
    select("#extensions-skills-list").textContent.includes("new-skill"), "manual refresh isolates configuration errors");
  const original = history.state.project;
  let finishOld;
  window.extensionRead = () => new Promise(resolve => {finishOld = resolve;});
  refresh.click();
  const beforeSwitch = window.extensionQueries.length;
  select("#settings-back").click();
  select("#projects-back").click();
  window.KagentNavigation.openWorkspace({name:"另一个项目", path:"C:\\Research\\Another"});
  check(window.extensionQueries.length === beforeSwitch && select("#sidebar-mcp-count").textContent === "13",
    "changing projects clears the prior project inventory and retains global services while the read is pending");
  await open("skills");
  check(!body.textContent.includes(skillDescription) && !body.textContent.includes(relativeSkillPath),
    "changing projects immediately clears the previous skill metadata");
  close();
  window.extensionRead = null;
  window.extensions = {...oldInventory, mcp:["other-project"], skill_details:[
    {name:"paper-review", description:"另一个项目的论文审读方法", issue:null},
  ]};
  finishOld(oldInventory); await settle();
  await open("mcp");
  check(window.extensionQueries.length === beforeSwitch + 1 &&
    select("#sidebar-mcp-count").textContent === "14" && body.textContent.includes("other-project") &&
    !body.textContent.includes("lab-index"), "discard stale reads before scanning the new project once");
  close();
  await open("skills");
  check(body.textContent.includes("另一个项目的论文审读方法") && !body.textContent.includes(skillDescription),
    "the same skill name in another project receives only the new project's metadata");
  close();
  window.extensions = oldInventory;
  window.KagentNavigation.openWorkspace(original); await settle();
  await openSettings();
  select('[data-settings-tab="servers"]').click();
  select("#library-servers").click();
  check(select("#workspace-settings").open && !select("#runtime-connect").hidden, "add a server inside environment settings");
  select("#runtime-host").value = "runtime-fixture";
  select("#runtime-helper").value = "/opt/env/helper.py";
  select("#runtime-connect").requestSubmit();
  await settle();
  const runtime = [...select("#runtime-remotes").children].find(row => row.querySelector("h4").textContent === "runtime-fixture");
  check(runtime?.textContent.includes("/opt/env/helper.py") && select("#runtime-connect").hidden &&
    JSON.parse(sessionStorage.getItem("fixture.fleet")).some(host => host.host === "runtime-fixture"),
    "a settings host uses the same SSH helper and saved fleet registration");
  runtime.querySelectorAll("button")[1].click();
  await settle();
  check(!runtime.isConnected && !JSON.parse(sessionStorage.getItem("fixture.fleet")).some(host => host.host === "runtime-fixture"),
    "removing a remote unregisters the same fleet entry");
  select("#settings-back").click();
  await openSettings();
  select('[data-settings-tab="general"]').click();
  select("#library-model").click();
  await settle();
  check(!select("#workspace-settings").open && !select("#chat-model-picker").hidden && draft.value === "接着核对实验",
    "settings opens the existing model picker and preserves the research draft");
  select("#chat-model-toggle").click();
  await open("sessions");
  const turns = [...document.querySelectorAll("#chat-log .chat-turn")];
  const last = turns.length - 1;
  const jump = body.querySelector(`[data-turn-index="${last}"]`);
  check(last >= 0 && jump?.textContent.includes(window.turns[last].user), "the session panel lists actual messages");
  jump.click();
  check(!dialog.open && turns[last].contains(document.activeElement), "jump to the chosen message in the chat history");
  await open("sessions");
  select("#library-new-session").click();
  await settle();
  check(!document.querySelector("#chat-log .chat-turn") && !draft.value && !window.turns.length,
    "a new session opens an independent empty conversation and draft");
  close();
  draft.value = "新课题的草稿";
  draft.dispatchEvent(new Event("input", {bubbles:true}));
  await open("sessions");
  const previous = body.querySelector('[data-session-id="1"]');
  check(previous && select('#sidebar-session-list [data-session-id="1"]'), "the earlier conversation remains listed in the sidebar");
  previous.click();
  await settle();
  check(document.querySelectorAll("#chat-log .chat-turn").length === turns.length && draft.value === "接着核对实验",
    "returning to a session restores the original conversation and draft");
  close();
  checkWorkspace("returning from sidebar navigation");
}

async function checkSoftwareUpdates() {
  const get = id => document.getElementById(id);
  const clockTick = () => new Promise(resolve => setTimeout(resolve, 0));
  const assert = (ok, why) => { if (!ok) throw Error(why); };
  const previous = window.__TAURI__.core.invoke;
  let state = {current_version:"0.1.0", phase:"unconfigured", version:null, notes:null};
  let corrupt = true;
  const actions = [];
  window.__TAURI__.core.invoke = async (command, args) => {
    if (command === "get_app_update_status") return {...state};
    if (!["check_app_update", "download_app_update", "install_app_update"].includes(command)) return previous(command, args);
    actions.push(command);
    if (command === "check_app_update") {
      state = {...state, phase:"available", version:"0.2.0", notes:"release <b>notes</b>"};
    } else {
      assert(args.version === "0.2.0", "only act on the inspected update");
      if (command === "download_app_update") {
        if (corrupt) throw Error("签名验证失败");
        state.phase = "downloaded";
      }
    }
    return {...state};
  };
  const tab = document.querySelector('[data-settings-tab="updates"]');
  try {
    window.KagentSettings.open("updates"); await clockTick();
    assert(get("updates-version").textContent === "0.1.0" && get("updates-check").hidden &&
      get("updates-auto").disabled && !actions.length, "unconfigured build reports its version locally");
    state.phase = "idle"; tab.click(); await clockTick();
    get("updates-auto").click();
    assert(localStorage.getItem("kagent.preferences.check-app-updates") === "true" && !actions.length,
      "opting into future launch checks does not download or install");
    get("updates-auto").click();
    get("updates-check").click(); await clockTick();
    assert(!get("updates-download").hidden && !get("updates-notes").children.length &&
      get("updates-notes").textContent.includes("<b>"), "show release notes as text");
    get("updates-download").click(); await clockTick();
    assert(get("updates-install").hidden && get("updates-feedback").textContent.includes("签名验证失败"),
      "failed verification permits download retry only");
    corrupt = false;
    get("updates-download").click(); await clockTick();
    assert(!get("updates-install").hidden && actions.at(-1) === "download_app_update", "downloading does not install");
    get("chat-question").readOnly = true; await clockTick();
    assert(get("updates-install").disabled, "install waits for the active research turn");
    get("chat-question").readOnly = false; await clockTick();
    get("updates-install").click(); await clockTick();
    assert(actions.at(-1) === "install_app_update" && get("updates-install").disabled,
      "handoff requires an explicit install and is not repeated");
  } finally {
    window.__TAURI__.core.invoke = previous;
    get("settings-back").click();
  }
}

async function checkResearchSettings() {
  const el = id => document.getElementById(id);
  const settle = () => new Promise(r => setTimeout(r, 0));
  const expect = (ok, message) => { if (!ok) throw Error(message); };
  const type = (id, value) => {
    el(id).value = value;
    el(id).dispatchEvent(new Event("input", {bubbles:true}));
  };
  document.querySelector('[data-library="settings"]').click();
  type("settings-search", "迭代");
  document.querySelector('#settings-search-results [data-result-tab="agent"]').click(); await settle();
  el("agent-scope").value = "application";
  el("agent-scope").dispatchEvent(new Event("change")); await settle();
  expect(el("agent-iterations").value === "6" && !el("agent-search-pages").value && !el("agent-context-sources").value,
    "preserve legacy iterations and leave optional budgets unset");
  for (const value of ["", "0", "-1", "4294967296", "1.5"]) {
    type("agent-iterations", value); el("agent-save").click(); await settle();
  }
  expect(!window.researchCalls.some(c => c.name === "save_agent_settings"), "reject invalid decision limits");
  document.querySelector('[data-agent-budget="10"]').click();
  expect(el("agent-iterations").value === "10", "a preset fills the editable budget");
  for (const id of ["agent-search-pages", "agent-context-sources"]) {
    for (const value of ["0", "-1", "1.5", "4294967296"]) {
      type(id, value); el("agent-save").click(); await settle();
    }
    type(id, "");
  }
  expect(!window.researchCalls.some(c => c.name === "save_agent_settings"), "reject invalid optional limits before saving");
  type("agent-iterations", "4294967295");
  type("agent-search-pages", "4"); type("agent-context-sources", "7");
  el("agent-save").click(); await settle();
  const limits = window.researchCalls.at(-1)?.settings;
  expect(limits?.max_iterations === 4294967295 && limits.max_search_pages === 4 && limits.max_context_sources === 7 &&
    el("review-max-iterations").placeholder === "4294967295", "save separate decision, page and source limits");
  type("agent-search-pages", "");
  el("agent-save").click(); await settle();
  const cleared = window.researchCalls.at(-1)?.settings;
  expect(cleared.max_search_pages === null && cleared.max_context_sources === 7, "clear one optional budget independently");
  el("agent-reset").click(); await settle();
  expect(el("agent-iterations").value === "10" && el("review-max-iterations").placeholder === "10" &&
    !el("agent-search-pages").value && !el("agent-context-sources").value,
    "restore the current research default in settings and composer");
  type("settings-search", "年份");
  const result = document.querySelector('#settings-search-results [data-result-tab="literature"]');
  expect(result, "search settings by the publication year parameter");
  result.click(); await settle();
  expect(el("literature-rows").value === "5", "existing default result count");
  type("literature-from-year", "2023"); type("literature-to-year", "2020");
  el("literature-save").click(); await settle();
  expect(!window.researchCalls.some(c => c.name === "save_literature_settings"), "reversed years cannot be saved");
  type("literature-to-year", "2025"); type("literature-rows", "9");
  type("literature-sort", "newest"); type("literature-work-type", "conference");
  el("literature-save").click(); await settle();
  const filters = window.researchCalls.at(-1)?.settings;
  expect(filters?.from_year === 2023 && filters.to_year === 2025 && filters.rows === 9 &&
    filters.sort === "newest" && filters.work_type === "conference", "save the exact search filters");
  el("literature-reset").click(); await settle();
  expect(el("literature-rows").value === "5" && !el("literature-to-year").value &&
    el("literature-sort").value === "relevance", "reset just this section to the tool defaults");
  document.querySelector('[data-settings-tab="reports"]').click(); await settle();
  type("report-format", "text");
  el("report-evidence").click();
  el("report-export").click(); await settle();
  const [settings, exported] = window.researchCalls.slice(-2);
  expect(settings.name === "save_report_settings" && settings.settings.format === "text" &&
    !settings.settings.include_evidence && exported.name === "export_session_report" &&
    exported.projectPath === history.state.project.path && exported.sessionId === 1 &&
    el("report-feedback").textContent.includes("会话.txt"), "export the active session using the visible settings");
  document.querySelector('[data-settings-tab="memory"]').click(); await settle();
  type("memory-host", "lab-a"); type("memory-workdir", "/srv/study");
  el("memory-query").click(); await settle();
  expect(el("memory-results").textContent.includes("使用基线 A"), "show the selected research memory scope");
  type("memory-workdir", "/srv/another");
  expect(!el("memory-results").textContent.includes("使用基线 A"), "changing scope clears the previous project memory");
  el("settings-back").click();
}

async function checkProjectBudgets() {
  const el = id => document.getElementById(id);
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const check = (ok, why) => { if (!ok) throw Error(why); };
  const a = {name:"study", path:"C:\\lab-a\\study"};
  const b = {name:"study", path:"C:\\lab-b\\study"};
  const set = (id, value) => {
    el(id).value = value;
    el(id).dispatchEvent(new Event("input", {bubbles:true}));
  };
  const scope = async value => {
    el("agent-scope").value = value;
    el("agent-scope").dispatchEvent(new Event("change", {bubbles:true}));
    await tick();
  };
  const open = async project => {
    window.KagentNavigation.openWorkspace(project);
    await tick();
    window.KagentSettings.open("agent");
    await tick();
    await scope("project");
  };
  const effective = () => el("review-max-iterations").placeholder;
  const invoke = window.__TAURI__.core.invoke;
  const contextWrites = [];
  let context = {dialogue:10,compact:true};
  window.__TAURI__.core.invoke = async (name,args) => {
    if (name === "get_session_context") return {...context};
    if (name === "save_session_context") {
      contextWrites.push(args.preferences);
      if (contextWrites.length === 1) throw Error("fixture write failed");
      context = {...args.preferences};
      return context;
    }
    return invoke(name,args);
  };
  try {
    await projectDocument();
    await open(a);
    if (!sessionStorage.getItem("fixture.budgetReopen")) {
      check(el("agent-iterations").value === "6" && effective() === "6" &&
        el("agent-scope-status").textContent.includes("沿用应用设置"), "a new project inherits the application budget");
      const historyLimit = el("session-dialogue-limit"), contextSave = el("session-context-save");
      check(historyLimit.value === "10" && contextSave.disabled && el("agent-reset").disabled,
        "an existing custom history length is preserved and an inherited budget cannot be reset");
      historyLimit.value = "16";
      historyLimit.dispatchEvent(new Event("change",{bubbles:true}));
      el("session-compact-dialogue").click();
      await scope("application");
      await scope("project");
      check(historyLimit.value === "16" && !el("session-compact-dialogue").checked && !contextSave.disabled &&
        !contextWrites.length && !window.researchCalls.some(call => call.name.startsWith("save_")),
        "changing the budget scope preserves the independent unsaved context");
      contextSave.click(); await tick();
      check(!contextSave.disabled && historyLimit.value === "16" && el("session-context-status").textContent.includes("fixture write failed"),
        "a context save failure keeps the entered values available for retry");
      contextSave.click(); await tick();
      check(context.dialogue === 16 && !context.compact && contextSave.disabled && el("agent-iterations").value === "6" &&
        !window.researchCalls.some(call => call.name.startsWith("save_")),
        "saving the context succeeds without creating a project budget override");
      set("agent-iterations", "14");
      set("agent-search-pages", "3");
      set("agent-context-sources", "8");
      el("agent-save").click();
      await tick();
      const saved = window.researchCalls.at(-1);
      check(saved?.name === "save_project_agent_settings" && saved.projectPath === a.path &&
        saved.settings.max_search_pages === 3 && saved.settings.max_context_sources === 8 &&
        effective() === "14", "save the full project budget and update its composer");
      el("settings-back").click();
      await open(b);
      check(effective() === "6" && el("agent-iterations").value === "6" && !el("agent-search-pages").value,
        "a project with the same name in another directory inherits its own effective budget");
      sessionStorage.setItem("fixture.budgetReopen", "yes");
      location.reload();
      return;
    }

    check(effective() === "14" && el("agent-iterations").value === "14" &&
      el("agent-search-pages").value === "3" && el("agent-context-sources").value === "8",
      "reopening the app restores all project limits");
    await scope("application");
    set("agent-iterations", "9");
    el("agent-save").click(); await tick();
    check(effective() === "14", "changing the application budget preserves an active project override");
    el("settings-back").click();
    await window.KagentModels.configure({provider:"deepseek",model:"deepseek-chat"});
    await tick();
    set("chat-question", "调研文献：graph learning");
    set("review-max-iterations", "4");
    el("chat-send").click(); await tick();
    const sent = window.chatRequests.shift();
    check(sent?.maxIterations === 4 && sent.projectPath === a.path,
      "a single-turn limit reaches chat_send with the selected project");
    sent.complete({user:sent.question, answer:"本轮结束", action:"research", mode:"model", evidence:[],
      agent_run:{iterations:4, max_iterations:4, tool_calls:0, stop_reason:"iteration_limit"}});
    await tick();
    const adjust = document.querySelector("#chat-log .agent-budget-settings");
    check(adjust?.closest(".agent-run-receipt").textContent.includes("本次 4 轮"),
      "a budget stop reports the actual turn limit");
    adjust.click(); await tick();
    check(el("agent-title").closest("dialog").open && !el("agent-title").closest("section").hidden &&
      el("agent-scope").value === "project", "a budget receipt opens the current project's Agent settings");
    check(el("agent-iterations").value === "14", "a single turn leaves the saved project limits intact");
    el("agent-reset").click(); await tick();
    check(window.researchCalls.at(-1)?.name === "reset_project_agent_settings" && effective() === "9" &&
      el("agent-iterations").value === "9" && !el("agent-search-pages").value &&
      el("agent-scope-status").textContent.includes("沿用应用设置"), "reset restores live application inheritance");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
}

async function checkModelSettings() {
  const select = selector => document.querySelector(selector);
  const settle = () => new Promise(resolve => setTimeout(resolve, 0));
  const check = (value, message) => { if (!value) throw Error(message); };
  const change = (selector, value) => {
    const control = select(selector);
    control.value = value;
    control.dispatchEvent(new Event("input", {bubbles:true}));
    control.dispatchEvent(new Event("change", {bubbles:true}));
  };
  select('[data-library="settings"]').click();
  select('[data-settings-tab="appearance"]').click();
  select("#settings-theme-light").click();
  check(document.documentElement.dataset.theme === "light", "appearance updates the window immediately");
  change("#settings-chat-size", "19");
  check(getComputedStyle(select("#chat-question")).fontSize === "19px", "appearance updates the research composer font");
  select('[data-settings-tab="general"]').click();
  change("#settings-send-key", "ctrl-enter");
  select("#settings-back").click();
  const draft = select("#chat-question");
  const enter = new KeyboardEvent("keydown", {key:"Enter", bubbles:true, cancelable:true});
  draft.dispatchEvent(enter);
  check(!enter.defaultPrevented, "Ctrl+Enter preference leaves ordinary Enter available for a new line");
  const reviewQuestion = "调研文献：graph benchmarks";
  change("#chat-question", reviewQuestion);
  select("#chat-form").requestSubmit();
  await settle();
  const running = window.chatRequests.at(-1);
  check(running.question === reviewQuestion && draft.value === "" && select("#chat-model-toggle").disabled,
    "start a review before editing model settings");
  select('[data-library="settings"]').click();
  select('[data-settings-tab="models"]').click();
  await settle();
  change("#settings-provider", "openai");
  await settle();
  const demoKey = "fixture-ui-password";
  check(select("#settings-key").type === "password", "provider key entry is masked");
  change("#settings-key", demoKey);
  select("#settings-save-key").click();
  await settle();
  check(!select("#settings-key").value &&
    !Array.from({length:localStorage.length}, (_, i) => localStorage.getItem(localStorage.key(i))).some(value => value.includes(demoKey)),
    "the credential is cleared after saving and is never persisted in web storage");
  check(!select("#settings-remove-key").disabled && !select("#settings-remove-key").hidden, "a saved Windows key can be removed");
  select("#settings-remove-key").click();
  await settle();
  window.delaySettingsCatalog = true;
  select('[data-settings-tab="models"]').click();
  check(select("#settings-provider").disabled && select("#settings-endpoint").disabled && select("#settings-add-model").disabled,
    "the previous connection cannot be edited or saved while its replacement catalog loads");
  window.resumeSettingsCatalog();
  await settle();
  change("#settings-provider", "custom");
  await settle();
  change("#settings-endpoint", "https://models.example.test/v1");
  change("#settings-model-id", "lab/research-chat");
  window.discoveryFailure = "fixture connection offline";
  select("#settings-refresh-models").click();
  await settle();
  check(select("#settings-catalog-error").textContent.includes(window.discoveryFailure) &&
    select("#settings-model-id").value === "lab/research-chat" && !select("#settings-retry").hidden,
    "failed discovery preserves a model draft and presents a retry");
  window.discoveryFailure = null;
  window.discoveryNotices = ["示例服务目录暂不可用（HTTP 429）"];
  select("#settings-retry").click();
  await settle();
  check(select("#settings-catalog-error").textContent.includes("429") &&
    select("#settings-model-id").value === "lab/research-chat" && select("#settings-endpoint").value === "https://models.example.test/v1",
    "settings distinguish discovery warnings and preserve the endpoint and model inputs");
  select("#settings-add-model").click();
  await settle();
  const selection = window.addedModels.at(-1);
  check(selection?.provider === "custom" && selection.model === "lab/research-chat" &&
    selection.base_url === "https://models.example.test/v1", "use the exact model and endpoint entered in settings");
  check(running.modelSelection.provider !== "custom", "a settings save leaves the submitted model snapshot intact");
  window.discoveryNotices = [];
  select("#settings-refresh-models").click();
  await settle();
  check(select("#settings-catalog-error").hidden && select("#settings-discovery-status").textContent.includes("目录已刷新"),
    "refresh for the saved endpoint clears old notices");
  const remoteReads = window.modelReads.filter(Boolean).length;
  running.complete({user:running.question, answer:"原模型的结果", action:"literature_search", mode:"model", evidence:[]});
  await settle();
  select("#settings-back").click();
  check(select("#chat-model-toggle").textContent.includes("lab/research-chat"),
    "saving a connection immediately updates the active research model");
  select("#chat-model-toggle").click();
  await settle();
  check(window.modelReads.filter(Boolean).length === remoteReads, "opening the composer reuses discovery from settings");
  change("#chat-model-search", "research-chat");
  const match = select('#chat-model-picker [data-model="lab/research-chat"]');
  check(match && match.getBoundingClientRect().height > 0, "custom models are searchable from the composer");
  change("#chat-model-search", "definitely-no-matching-model");
  const previous = select('#chat-model-picker [data-model="lab/research-chat"]');
  check(!previous || previous.getBoundingClientRect().height === 0, "model search filters unmatched items");
  select("#chat-model-toggle").click();
}

async function checkSavedModelProfiles() {
  const get = id => document.getElementById(id);
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const check = (value, message) => { if (!value) throw Error(message); };
  const groups = () => [...get("settings-profiles").querySelectorAll(".profile-connection")];
  const set = (id, value, event) => {
    get(id).value = value;
    get(id).dispatchEvent(new Event(event, {bubbles:true}));
  };
  try {
    window.KagentNavigation.openWorkspace();
    window.KagentSettings.open("models");
    await tick();
    get("settings-refresh-models").click();
    await tick();
    check(!groups().length && get("settings-active-profile").textContent === "本地模式",
      "discovery and local mode do not create saved profiles");
    for (const [host, model] of [["a", "shared"], ["b", "shared"], ["a", "second"]]) {
      get("settings-new-profile").click();
      set("settings-provider", "custom", "change");
      set("settings-endpoint", "https://" + host + ".example/v1", "input");
      set("settings-model-id", model, "input");
      get("settings-add-model").click();
      await tick();
    }
    check(groups().length === 2 && groups()[0].querySelectorAll(".profile-model").length === 2,
      "models share an API connection card only when their provider and endpoint match");
    const other = groups()[1];
    other.querySelector("button").click();
    check(window.modelWrites.at(-1)?.selection.base_url === "https://b.example/v1", "select the named endpoint");
    window.modelWrites.at(-1).save(); await tick();
    check(get("settings-active-profile").textContent.includes("b.example") && groups()[1].querySelector("button").disabled,
      "active identity distinguishes the same model at another address");
    groups()[1].querySelector('button[aria-label^="编辑"]').click();
    check(get("settings-endpoint").value === "https://b.example/v1" && get("settings-model-id").value === "shared",
      "the edit form uses the exact selected saved profile");
    set("settings-model-id", "updated", "input");
    get("settings-add-model").click(); await tick();
    check(groups().length === 2 && groups()[1].querySelector(".profile-model > span").textContent === "updated" &&
      !groups()[1].textContent.includes("shared") && get("chat-model-name").textContent === "updated",
      "editing replaces only the selected profile and changes the composer model");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
}

async function checkSpecialistSettings() {
  const cards = () => [...document.querySelectorAll(".specialist-card")];
  const button = (card, text) => [...card.querySelectorAll("button")].find(el => el.textContent === text);
  const get = id => document.getElementById(id);
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const check = (ok,why) => { if (!ok) throw Error(why); };
  const invoke = window.__TAURI__.core.invoke;
  let profiles = [{id:"research-editor",name:"科研写作编辑",instructions:"保留原意",builtin:true}];
  window.__TAURI__.core.invoke = (name,args) => {
    if (name === "list_specialists") return Promise.resolve([...profiles]);
    if (name === "save_specialist") {
      const result = {id:args.previous?.id || "editor-id", name:args.name, instructions:args.instructions, builtin:false};
      profiles = [...profiles.filter(p => p.id !== result.id),result];
      return Promise.resolve(result);
    }
    if (name === "delete_specialist") {
      profiles = profiles.filter(p => p.id !== args.previous.id);
      return Promise.resolve(null);
    }
    return invoke(name,args);
  };
  try {
    window.KagentNavigation.openWorkspace();
    window.KagentSettings.open("specialists"); await tick();
    await window.KagentModels.configure({provider:"deepseek", model:"deepseek-chat"});
    button(cards()[0],"查看指令").click();
    check(get("specialists-instructions").readOnly && get("specialists-save").hidden, "built-in instructions are read-only");
    get("specialists-new").click();
    get("specialists-name").value = "写作顾问";
    get("specialists-instructions").value = "核对数字";
    get("specialists-save").click(); await tick();
    button(cards()[1],"编辑").click();
    get("specialists-instructions").value = "核对数字和单位";
    get("specialists-save").click(); await tick();
    check(cards().length === 2 && cards()[1].textContent.includes("核对数字和单位"), "editing a specialist retains its ID");
    button(cards()[1],"使用专家").click();
    check(!get("workspace-settings").open && get("chat-assistant-chip").textContent.includes("写作顾问"), "attach the selected specialist");
    get("chat-question").value = "审读结果段";
    get("chat-question").dispatchEvent(new Event("input"));
    get("chat-form").requestSubmit(); await tick();
    const req = window.chatRequests.at(-1);
    check(req?.specialistId === "editor-id" && req.question === "审读结果段" && !req.workflowId, "send one normal specialist consultation");
    req.complete({user:req.question,answer:"专家咨询 · 写作顾问",action:"research",mode:"model",evidence:[]});
    await tick();
    window.KagentSettings.open("specialists"); await tick();
    button(cards()[1],"删除").click();
    button(cards()[1],"确认删除").click(); await tick();
    check(cards().length === 1 && profiles.length === 1, "confirmed delete removes only the custom specialist");
    await fetch("/report", {method:"POST",body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST",body:String(error.stack || error)});
  }
}

async function checkWorkflowEditor() {
  const get = id => document.getElementById(id);
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const check = (ok, why) => { if (!ok) throw Error(why); };
  const set = (id, value, event = "input") => {
    get(id).value = value;
    get(id).dispatchEvent(new Event(event, {bubbles:true}));
  };
  const node = id => get("wf-graph").querySelector('[data-step-id="' + id + '"]');
  const layers = () => [...get("wf-graph").children].map(group =>
    [...group.querySelectorAll("button")].map(b => b.dataset.stepId).join(",")).join("/");
  const builtin = {id:"evidence-review",title:"证据审读",description:"审读所给材料",builtin:true,
    steps:[["claims","提取结论",[]],["evidence","整理依据",[]],["review","核对证据",["claims","evidence"]]]
      .map(([id,title,depends_on]) => ({id,title,instructions:title,depends_on,specialist_id:null}))};
  const profiles = [{id:"research-editor",name:"科研写作编辑",instructions:"保留原意",builtin:true}];
  let stored = null, changed = null, removed;
  const invoke = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = (name,args) => {
    if (name === "list_specialists") return Promise.resolve(profiles);
    if (name === "list_workflow_templates") return Promise.resolve(structuredClone(stored ? [builtin,stored] : [builtin]));
    if (name === "save_workflow_template") {
      changed = structuredClone(args);
      if (JSON.stringify(changed.previous) !== JSON.stringify(stored)) return Promise.reject("过期版本");
      stored = changed.template;
      return Promise.resolve(structuredClone(stored));
    }
    if (name === "delete_workflow_template") {
      removed = structuredClone(args);
      stored = null;
      return Promise.resolve();
    }
    return invoke(name,args);
  };
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace();
    await window.KagentModels.configure({provider:"deepseek",model:"deepseek-chat"});
    window.KagentSettings.open("workflows"); await tick();
    check(layers() === "claims,evidence/review" && get("wf-step").disabled && get("wf-save").hidden,
      "built-in workflow shows two independent inputs and their dependent stage as read-only");
    get("wf-copy").click();
    check(!get("wf-step").disabled && get("wf-use").disabled, "a copy is editable and requires saving before use");
    set("wf-title", "二次审读"); node("review").click();
    const claim = [...get("wf-deps").children].find(label => label.textContent === "提取结论");
    claim.querySelector("input").click();
    set("wf-specialist", "research-editor", "change");
    get("wf-after").click();
    const finalId = get("wf-graph").querySelector('[aria-pressed="true"]').dataset.stepId;
    set("wf-step-title", "交付意见"); set("wf-instructions", "汇总审读意见");
    check(layers() === "claims,evidence/review/" + finalId, "adding a dependent step renders a new graph stage");
    node("evidence").click(); get("wf-remove").click();
    check(layers() === "claims,review/" + finalId, "removing a node clears its incoming references from remaining nodes");
    get("wf-save").click(); await tick();
    const first = structuredClone(stored);
    check(changed?.previous === null && first.id !== builtin.id && !first.builtin &&
      first.steps.find(s => s.id === "review")?.specialist_id === "research-editor" &&
      first.steps.find(s => s.id === finalId)?.depends_on.join() === "review" && builtin.steps.length === 3,
      "copy saves its own stable ID, specialist and surviving dependencies");
    set("wf-description", "记录变更原因"); get("wf-save").click(); await tick();
    check(changed.previous.description === first.description && stored.id === first.id &&
      stored.description === "记录变更原因", "editing sends the previous saved revision with the same ID");
    get("wf-use").click(); await tick();
    check(!get("workspace-settings").open && get("chat-assistant-chip").textContent.includes("二次审读"), "attach saved workflow to chat");
    set("chat-question", "审读这段结果"); get("chat-form").requestSubmit(); await tick();
    const req = window.chatRequests.at(-1);
    check(req?.workflowId === first.id && !req.specialistId && req.question === "审读这段结果", "chat submits the saved workflow ID with the user's material");
    req.complete({user:req.question,answer:"工作流 · 二次审读",action:"research",mode:"model",evidence:[]}); await tick();
    window.KagentWorkflows.open(first.id); await tick();
    get("wf-delete").click(); await tick();
    check(get("wf-confirm").open && !removed, "delete awaits confirmation");
    get("wf-confirm").querySelector('[value="ok"]').click();
    for (let attempt = 0; !removed && attempt < 40; attempt++) await new Promise(resolve => setTimeout(resolve, 10));
    check(removed?.id === first.id && removed.previous.description === "记录变更原因" &&
      !get("wf-library").querySelector('[data-workflow-id="' + first.id + '"]') && node("evidence"),
      "deletion uses the saved revision and restores the original built-in template");
    await fetch("/report", {method:"POST",body:"ok"});
  } catch (error) { await fetch("/report", {method:"POST",body:String(error.stack || error)}); }
}

async function exerciseChat() {
  const sel = selector => document.querySelector(selector);
  const check = (condition, message) => { if (!condition) throw new Error(message); };
  const settle = () => new Promise(resolve => setTimeout(resolve, 0));
  const input = sel("#chat-question");
  const log = sel("#chat-log");
  const form = sel("#chat-form");
  function type(value) { input.value = value; input.dispatchEvent(new Event("input")); }
  function enter(opts = {}) {
    const key = new KeyboardEvent("keydown", {key: "Enter", bubbles: true, cancelable: true, ...opts});
    input.dispatchEvent(key);
    return key;
  }

  check(!sel("#chat-clear").hidden && !sel("#chat-reload").hidden && sel("#chat-error").textContent.includes("记录文件损坏"),
    "allow clearing or reloading even when the first attempt to read history fails");
  sel("#chat-clear").click();
  sel("#chat-cancel-clear").click();
  check(!window.clearCount && sel("#chat-confirm").hidden, "cancel recovery without erasing unreadable history");
  window.historyError = "";
  sel("#chat-reload").click();
  await settle();
  checkWorkspace("restored conversation");
  check(log.offsetHeight > 0 && log.textContent.includes("已保存的回复"), "show restored history immediately");
  const send = sel("#chat-send");
  check(send.getAttribute("aria-label") === "发送消息", "the send icon has a Chinese accessible name");
  const controls = [...form.querySelectorAll("button, input, [role=button]")];
  const controlNames = controls.map(node => [node.title, node.getAttribute("aria-label"), node.textContent].join(" "));
  check(!form.querySelector("audio,[x-webkit-speech]") &&
    controlNames.some(name => /语音|voice/i.test(name)) &&
    sel("#voice-toggle").getAttribute("aria-pressed") === "false" && sel("#voice-panel").hidden,
    "the composer offers opt-in local speech and leaves the microphone off by default");
  let shell = input.parentElement;
  while (form.contains(shell) && !(shell.contains(send) && parseFloat(getComputedStyle(shell).borderTopLeftRadius) > 0)) {
    shell = shell.parentElement;
  }
  check(form.contains(shell), "the textarea and submit button share one rounded input container");
  const modelToggle = sel("#chat-model-toggle");
  const modelPicker = sel("#chat-model-picker");
  const cloudOption = () => modelPicker.querySelector('[data-provider="anthropic"][data-model="claude-sonnet-fixture"]');
  type("模型选择加载中");
  form.requestSubmit();
  check(send.disabled && window.chatRequests.length === 0, "wait for the saved model before sending the first draft");
  window.finishInitialCatalog();
  await settle();
  check(window.modelReads.includes(false) && !window.modelReads.includes(true) && /deepseek/i.test(modelToggle.textContent),
    "initialize with the configured model without fetching the cloud catalogs");
  type("保留这段草稿");
  modelToggle.focus();
  modelToggle.click();
  await settle();
  check(window.modelReads.includes(true) && !modelPicker.hidden && cloudOption(),
    "opening the selector obtains available models from the provider catalog");
  modelToggle.dispatchEvent(new KeyboardEvent("keydown", {key:"ArrowDown", bubbles:true}));
  check(modelPicker.contains(document.activeElement), "arrow keys focus selectable models");
  document.activeElement.dispatchEvent(new KeyboardEvent("keydown", {key:"Escape", bubbles:true}));
  check(modelPicker.hidden && document.activeElement === modelToggle, "Escape dismisses the selector and returns focus");
  modelToggle.click();
  await settle();
  cloudOption().click();
  const failedSave = window.modelWrites.shift();
  check(failedSave && send.disabled && !window.chatRequests.length, "wait for selection confirmation before sending");
  failedSave.reject("无法保存模型");
  await settle();
  check(/deepseek/i.test(modelToggle.textContent) && input.value === "保留这段草稿",
    "a failed save preserves both the previous active model and the draft");
  if (modelPicker.hidden) modelToggle.click();
  await settle();
  window.holdRefresh = true;
  sel("#chat-model-refresh").click();
  cloudOption().click();
  const nextModel = window.modelWrites.shift();
  check(nextModel.selection.provider === "anthropic" && nextModel.selection.model === "claude-sonnet-fixture",
    "save the selected provider and exact model ID");
  nextModel.save();
  await settle();
  window.finishRefresh();
  await settle();
  const modelBox = modelToggle.getBoundingClientRect();
  const sendBox = send.getBoundingClientRect();
  check(/claude/i.test(modelToggle.textContent) && modelBox.width > 0 &&
    modelBox.right <= sendBox.left + 1 && modelBox.bottom > sendBox.top && modelBox.top < sendBox.bottom &&
    modelBox.left >= form.getBoundingClientRect().left && sendBox.right <= innerWidth,
    "active model and send arrow share the composer toolbar at every window size");
  type(("请核对 /srv/" + "project/".repeat(15) + "\n").repeat(20));
  const box = shell.getBoundingClientRect();
  const arrow = send.getBoundingClientRect();
  checkWorkspace("multiline composer");
  check(box.left >= 0 && box.right <= innerWidth + 1 && arrow.width > 0 && arrow.height > 0 &&
    arrow.left >= box.left && arrow.right <= box.right + 1 && arrow.top >= box.top && arrow.bottom <= box.bottom + 1 &&
    input.scrollHeight > input.clientHeight, "long multiline drafts scroll inside the composer and preserve the send control");
  const templates = sel("#chat-templates");
  const toggle = sel("#chat-templates-toggle");
  type("请替换后核对");
  input.focus();
  input.setSelectionRange(1, 3);
  toggle.focus();
  toggle.click();
  sel("#chat-add-examples-toggle").click();
  check(!templates.hidden && toggle.getAttribute("aria-expanded") === "true", "task examples open from the composer");
  const example = templates.querySelector("button[data-draft]");
  const sampleBox = example.getBoundingClientRect();
  check(example.contains(document.elementFromPoint(sampleBox.x + sampleBox.width / 2, sampleBox.y + sampleBox.height / 2)),
    "the first task example is visible and clickable at this window size");
  example.click();
  check(templates.hidden && toggle.getAttribute("aria-expanded") === "false" &&
    input.value === "请" + example.dataset.draft + "后核对" && document.activeElement === input &&
    !window.chatRequests.length, "choosing a template replaces just the selection and leaves a draft for editing");
  toggle.focus();
  toggle.click();
  document.activeElement.dispatchEvent(new KeyboardEvent("keydown", {key:"Escape", bubbles:true}));
  check(templates.hidden, "Escape closes task examples");
  toggle.click();
  log.dispatchEvent(new PointerEvent("pointerdown", {bubbles:true}));
  log.click();
  check(templates.hidden, "clicking the conversation closes task examples");
  type("");
  toggle.click();
  sel("#chat-add-examples-toggle").click();
  const exportExample = templates.querySelector('button[data-draft="导出研究报告"]');
  exportExample.click();
  check(templates.hidden && input.value === "导出研究报告" && document.activeElement === input &&
    !window.chatRequests.length && !sel("#literature-hint").hidden && sel("#literature-hint").textContent.includes("任务编号"),
    "the report example fills an editable draft and explains the optional task ID");
  enter();
  const originalExport = window.chatRequests.shift();
  originalExport.reject("导出失败");
  await settle();
  enter();
  const repeatedExport = window.chatRequests.shift();
  check(repeatedExport.question === originalExport.question && repeatedExport.requestId === originalExport.requestId,
    "retrying report delivery in the same project reuses its request ID");
  repeatedExport.reject("导出失败");
  await settle();
  const originalWorkspace = history.state;
  const otherProject = "C:\\other-project";
  history.replaceState({...originalWorkspace, project:{path:otherProject}}, "");
  enter();
  const otherExport = window.chatRequests.shift();
  check(otherExport.projectPath === otherProject && otherExport.requestId !== originalExport.requestId,
    "export from a different project gets a new delivery identity");
  otherExport.reject("没有科研计划");
  await settle();
  history.replaceState(originalWorkspace, "");
  const naturalReading = "这篇研究的证据支持作者的解释吗？\n论文材料";
  type(naturalReading);
  enter();
  const inFirstProject = window.chatRequests.shift();
  window.turns.push({user:naturalReading, request_id:inFirstProject.requestId, action:"research",
    answer:"第一项目的阅读结果", mode:"model", evidence:[]});
  inFirstProject.reject("回执连接中断");
  await settle();
  history.replaceState({...originalWorkspace, project:{path:otherProject}}, "");
  enter();
  await settle();
  const inSecondProject = window.chatRequests.shift();
  check(inSecondProject.projectPath === otherProject && inSecondProject.requestId !== inFirstProject.requestId,
    "a saved, model-selected reading receives a new identity after a project change");
  inSecondProject.reject("测试结束");
  await settle();
  window.turns.pop();
  history.replaceState(originalWorkspace, "");
  type("哪台内存最多？");
  input.dispatchEvent(new CompositionEvent("compositionstart"));
  check(!enter().defaultPrevented && !window.chatRequests.length, "IME enter must not send");
  input.dispatchEvent(new CompositionEvent("compositionend"));
  check(!enter({shiftKey:true}).defaultPrevented && !window.chatRequests.length, "Shift+Enter must leave native newline");
  enter(); form.requestSubmit(); enter();
  check(window.chatRequests.length === 1 && input.value === "" && input.readOnly && send.disabled && toggle.disabled && modelToggle.disabled,
    "a single in-flight chat send clears the composer and keeps its controls locked");
  const selections = window.sessionSelections.length;
  sel('[data-library="sessions"]').click();
  await settle();
  sel("#library-new-session").click();
  await settle();
  check(window.sessionSelections.length === selections && input.readOnly && input.value === "" &&
    [...log.querySelectorAll(".chat-user")].some(row => row.textContent === "哪台内存最多？"),
    "a pending answer cannot be moved to a newly selected session");
  if (sel("#workspace-library").open) sel("#library-close").click();
  const pendingSend = send.getBoundingClientRect();
  check(pendingSend.bottom <= innerHeight + 1 && send.contains(document.elementFromPoint(
    pendingSend.x + pendingSend.width / 2, pendingSend.y + pendingSend.height / 2)),
    "the pending send remains visible after visiting the session list");
  const first = window.chatRequests.shift();
  check(first.modelSelection.provider === "anthropic" && first.modelSelection.model === "claude-sonnet-fixture",
    "send the confirmed provider and model with the turn");
  first.reject("记录已修改，请重新读取");
  await settle();
  check(input.value === "哪台内存最多？" && !input.readOnly && !sel("#chat-error").hidden &&
    [...log.querySelectorAll("details.agent-run-receipt")].at(-1)?.textContent.includes("记录已修改"),
    "retain the draft and failed execution");
  check(!sel("#chat-reload").hidden && !sel("#chat-reload").disabled, "reload available after failed send");
  window.turns[0].answer = "其他窗口更新了回复";
  sel("#chat-reload").click();
  await settle();
  check(log.textContent.includes("其他窗口更新了回复") && input.value === first.question, "reload latest history without losing draft");
  sel("#chat-send").click();
  const retry = window.chatRequests.shift();
  check(retry.question === first.question && retry.requestId === first.requestId && /^[0-9a-f-]{36}$/i.test(first.requestId),
    "retry reuses the original valid request ID");
  sel("#projects-back").click();
  const home = await projectDocument();
  retry.complete({user: retry.question, answer: "<strong>node-b</strong>", mode:"model", evidence:[
    {host: "node-b", last_success_ms: 1700000000000, status: "采样成功", stale: true}
  ]});
  await settle();
  home.getElementById("workspace-tab").click();
  check(log.querySelectorAll(".chat-turn").length === 2 && !input.value &&
    log.textContent.includes("模型回复") && log.textContent.includes("<strong>node-b</strong>") &&
    !log.querySelector("strong"), "multi-turn chat, literal model text and mode");
  log.querySelector(".turn-sources summary").click();
  check(log.querySelector(".turn-sources").open && log.textContent.includes("样本陈旧") &&
    log.textContent.includes("采样成功") && log.textContent.includes("2023"), "source host/time/health is readable");
  type("在全部服务器的 /srv/project 执行目录巡检");
  enter();
  const dispatch = window.chatRequests.shift();
  check(dispatch.requestId !== first.requestId, "a new task receives a distinct request ID");
  dispatch.complete({user:dispatch.question, answer:"已分配两台服务器", mode:"local", request_id:dispatch.requestId, evidence:[]});
  await settle();
  const task = {operation:"op-01", host:"node-a", workdir:"/srv/project", kind:"目录巡检", state:"running",
    reason:"空闲资源满足条件", detail:"正在跟踪作业", output:"[stderr] <em>permission denied</em>", exit_code:null, request_id:dispatch.requestId};
  const peer = {...task, operation:"op-02", host:"node-b", output:"", finding_count:136};
  check(window.jobChecks.length === 1, "polls never overlap a slow backend response");
  const followup = {...task, operation:"op-03", kind:"磁盘用量检查", step_index:2, step_count:2, state:"waiting", output:""};
  window.jobChecks.shift().resolve([task, peer, followup]);
  await settle();
  const jobs = sel("#chat-jobs");
  const jobsToggle = sel("#chat-jobs-toggle");
  if (innerWidth <= 720) {
    const availableHeight = log.clientHeight;
    check(jobsToggle?.offsetHeight > 0 && jobsToggle.textContent.includes("3") &&
      jobsToggle.getAttribute("aria-expanded") === "false" && !jobs.offsetHeight,
      "narrow windows keep receipts collapsed and show the receipt count");
    const composerBottom = form.getBoundingClientRect().bottom;
    jobsToggle.click();
    check(jobsToggle.getAttribute("aria-expanded") === "true" && document.activeElement === jobs &&
      jobs.offsetHeight > 0 && jobs.getBoundingClientRect().bottom <= log.getBoundingClientRect().top + 1 &&
      Math.abs(form.getBoundingClientRect().bottom - composerBottom) <= 1,
      "opening narrow receipts shows a separate row above the transcript without moving the composer");
    const sendError = sel("#chat-error");
    type("请核对项目结果。\n".repeat(20));
    sendError.textContent = "模型请求超时，请检查连接并重试。".repeat(16);
    sendError.hidden = false;
    const stressedBottom = form.getBoundingClientRect().bottom;
    check(stressedBottom <= innerHeight + 1 && log.clientHeight >= 20,
      `expanded receipts keep a long draft visible (${stressedBottom}px of ${innerHeight}px, log ${log.clientHeight}px)`);
    sendError.hidden = true;
    sendError.textContent = "";
    type("");
    jobs.dispatchEvent(new KeyboardEvent("keydown", {key:"Escape", bubbles:true, cancelable:true}));
    check(!jobs.offsetHeight && jobsToggle.getAttribute("aria-expanded") === "false" &&
      document.activeElement === jobsToggle && log.clientHeight === availableHeight,
      "Escape restores the transcript height and returns focus to the receipt toggle");
    jobsToggle.click();
  } else {
    check(jobsToggle && !jobsToggle.offsetHeight && jobs.getBoundingClientRect().left >= form.getBoundingClientRect().right,
      "wide windows show receipts alongside the conversation");
    const dock = sel("#chat-dock");
    jobs.focus();
    dock.style.width = "500px";
    check(jobsToggle.offsetHeight > 0 && jobsToggle.getAttribute("aria-expanded") === "true" &&
      jobs.offsetHeight > 0 && document.activeElement === jobs,
      "narrowing the workspace keeps an actively focused receipt panel open");
    dock.style.removeProperty("width");
  }
  checkWorkspace("conversation with receipts");
  const compactModel = modelToggle.getBoundingClientRect();
  const compactSend = send.getBoundingClientRect();
  check(compactModel.width > 0 && compactModel.left >= form.getBoundingClientRect().left &&
    compactModel.right <= compactSend.left + 1 && compactSend.right <= form.getBoundingClientRect().right &&
    document.documentElement.scrollWidth <= innerWidth, "a long model label leaves room for send beside live task receipts");
  check(jobs.textContent.includes("第 2/2 步") && jobs.textContent.includes("等待前置步骤"), "display ordered waiting steps");
  check(jobs && jobs.offsetHeight > 0 && jobs.textContent.includes("node-a") && jobs.textContent.includes("/srv/project") &&
    jobs.textContent.includes("permission denied") && jobs.textContent.includes("空闲资源满足条件") &&
    jobs.querySelector(".receipt-warning:not([hidden])") && !jobs.querySelector("em") &&
    jobs.querySelectorAll(".receipt-group").length === 1 && jobs.textContent.includes(dispatch.question) &&
    jobs.textContent.includes("node-b"), "group both assignments by the original request and display literal live errors");
  check(!window.evidenceChecks.length, "collapsed receipts must not fetch evidence");
  window.KagentNavigation.openWorkspace({name:"图谱研究", path:"C:\\Research\\Graphs"});
  await settle();
  const historyDialog = sel("#task-history");
  const items = sel("#task-history-items");
  sel("#open-task-history").click();
  const firstList = window.replayReads.shift();
  check(historyDialog.open && firstList.name === "list_task_runs" && firstList.page === 1, "open task list without submitting a chat");
  firstList.resolve({tasks:[
    {id:dispatch.requestId,workdir:"/experiment",host_count:2,step_count:2,operation_count:4,succeeded:1,failed:0,uncertain:1},
    {id:"research-one",topic:"图学习",host_count:2,step_count:4,operation_count:4,succeeded:1,failed:0,uncertain:0}
  ],has_more:false});
  await settle();
  check(items.textContent.includes("/experiment") && items.textContent.includes("待核对 1"), "show persisted receipts in the task list");
  items.querySelectorAll("button")[1].click();
  const planRead = window.replayReads.shift();
  check(planRead.name === "research_plan" && planRead.taskId === "research-one", "select mixed research by its parent identity");
  const validDoi = "https://doi.org/10.1234/paper";
  const metricLine = "accuracy: n=2, mean=0.85, min=0.8, max=0.9";
  const measured = {ordinal:2,host:"node-a",stats:{n:2,mean:0.85,min:0.8,max:0.9},unit:"fraction",
    dataset:"benchmark <img>",dataset_version:"v1",split:"held-out",definition:"correct/total",aggregation:"micro",
    metrics_sha256:"a".repeat(64),manifest_sha256:"b".repeat(64),sample_count:17,
    split_file_sha256:"c".repeat(64),membership_sha256:"d".repeat(64)};
  const peerMeasurement = {...measured,ordinal:3,host:"node-b",stats:{n:2,mean:0,min:0,max:0},split_file_sha256:"e".repeat(64)};
  const legacyMeasurement = {...peerMeasurement,sample_count:null,split_file_sha256:null,membership_sha256:null};
  const comparisons = [{metric:"accuracy",status:"incompatible",split_verification:"verified",observation_verification:"verified",
    prediction_verification:"different", reasons:[], rows:[measured,peerMeasurement].map((row,index) => ({
      ...row,sample_count:2,observed_sample_count:2,observed_membership_sha256:row.membership_sha256,
      stats:{n:2,mean:0.5,min:0,max:1},predictions_file_sha256:"9".repeat(64),prediction_checked_count:2,prediction_mismatch_count:index * 2
    }))},
    {metric:"F1",status:"incompatible",split_verification:"different",observation_verification:"different",reasons:["聚合方式不同"],
      rows:[measured,{...peerMeasurement,aggregation:"macro",membership_sha256:"f".repeat(64)}]},
    {metric:"recall",status:"insufficient",split_verification:"insufficient",observation_verification:"insufficient",reasons:["步骤 3 缺少口径文件"],
      rows:[measured,{...legacyMeasurement,stats:null}]},
    {metric:"precision",status:"comparable",reasons:[],rows:[{...legacyMeasurement,ordinal:2,host:"node-a"},legacyMeasurement]},
    {metric:"AUC",status:"insufficient",split_verification:"declaration_only",reasons:["尚无清单"],
      rows:[{host:"node-a",ordinal:2,split:null},{host:"node-b",ordinal:3,split:null}]}];
  const planFixture = {goal:"比较图学习实验",topic:"图学习",phase:"等待澄清",task_id:"research-one",project:history.state.project.path,
    comparisons,
    control:{revision:0,state:"active",events:[]}, provenance:[{ordinal:2,kind:"metrics",host:"node-a",workdir:"/<img>",
      operation:"op-a",exit_code:0,verified:false,checks:[{label:"缺少 F1",verified:false}],evidence:metricLine,
      log_status:"tracking",dropped:2,findings:[{kind:"diagnostic",stream:"stderr",offset:1,end:9,excerpt:"<img>error"}]},
      {ordinal:3,kind:"metrics",host:"node-b",workdir:"/experiment",operation:"op-b",verified:true}],
    decision:{model:{provider:"custom",model:"planner"},revision:4,rounds:2,limit:9,status:"needs_clarification",
      approved:[1],detail:"请核对指标",question:{slot:"unit",question:"指标单位是什么？"}},steps:[
    {ordinal:1,kind:"literature",state:"succeeded",dependencies:[]},
    {ordinal:2,kind:"metrics",state:"waiting",host:"node-a",workdir:"/<img>",reason:"等待主机",dependencies:[]},
    {ordinal:3,kind:"metrics",state:"succeeded",host:"node-b",workdir:"/experiment",operation:"op-b",dependencies:[]},
    {ordinal:4,kind:"join",state:"waiting",dependencies:[1,2,3]}
  ],report:"书目\nDOI：" + validDoi + "\n步骤 2 · node-a · /<img>/metrics.csv\n" + metricLine +
      "\nDOI：https://doi.org/10.1234/untrusted\n步骤 2 · node-a · /<img>/metrics.csv\n" + metricLine +
      "\nPMID 123 · https://pubmed.ncbi.nlm.nih.gov/123/\n来源链接：https://openalex.org/W2",
      report_sources:{2:2,3:2},source_urls:[validDoi,"https://pubmed.ncbi.nlm.nih.gov/123/","https://openalex.org/W2"]};
  planRead.resolve(planFixture);
  await settle();
  check(items.textContent.includes("依赖步骤 1、2") && items.textContent.includes("node-a") && !items.querySelector("img") &&
    items.querySelectorAll(".doi-source").length === 3 && sel("#task-history-next").hidden,
    "show bound branches and verified literature separately from untrusted metrics");
  const metricSource = sel("#plan-source-2");
  const comparison = sel("#plan-comparison");
  const metricCards = comparison.querySelectorAll("article");
  check(!comparison.hidden && metricCards.length === 5 && metricCards[0].textContent.includes("口径不同") &&
    metricCards[1].textContent.includes("聚合方式不同") && metricCards[2].textContent.includes("步骤 3 缺少口径文件") &&
    metricCards[0].querySelectorAll("tbody tr")[1].cells[3].textContent === "0" &&
    metricCards[2].querySelectorAll("tbody tr")[1].cells[2].textContent === "—",
    "show all comparability outcomes and preserve measured zero separately from missing observations");
  check([...metricCards].map(card => card.querySelector(".comparison-split").textContent).join(",") ===
    "样本集合一致,样本集合不同,样本集合待核验,仅有划分声明,尚无划分记录" && !metricCards[3].querySelector("details").textContent.includes("划分样本数"),
    "distinguish verified, changed, incomplete and legacy declaration-only memberships");
  const records = metricCards[0].querySelector("details");
  check([...comparison.querySelectorAll(".comparison-observations")].map(p => p.textContent).join(",") ===
    "指标样本与划分一致,指标样本与划分不同,指标样本待核验", "show per-metric coverage verdicts only for observation-aware receipts");
  records.open = true;
  check(records.textContent.includes("a".repeat(64)) && records.textContent.includes("benchmark <img>") && !records.querySelector("img"),
    "allow inspection of verified dataset, split, metric definition and source file hashes as text");
  const nodeRecords = [...records.querySelectorAll("dl")];
  check(comparison.querySelectorAll(".comparison-predictions").length === 1 &&
    metricCards[0].querySelector(".comparison-predictions").textContent === "预测与准确率逐样本不同" &&
    nodeRecords.every(row => row.textContent.includes("预测核对数2") && row.textContent.includes("predictions.csv SHA-256" + "9".repeat(64))) &&
    nodeRecords[0].textContent.includes("预测不符数0") && nodeRecords[1].textContent.includes("预测不符数2"),
    "show the prediction verdict and each node's checked and mismatched rows, including zero");
  check(nodeRecords.every(row => row.textContent.includes("划分样本数2") && row.textContent.includes("指标样本数2") &&
    row.textContent.includes("指标样本集合 SHA-256" + "d".repeat(64)) && row.textContent.includes("样本集合 SHA-256" + "d".repeat(64))) &&
    nodeRecords[0].textContent.includes("split.csv SHA-256" + "c".repeat(64)) &&
    nodeRecords[1].textContent.includes("split.csv SHA-256" + "e".repeat(64)),
    "display each source hash and its independently verified selected sample count and digest");
  metricCards[0].querySelectorAll(".plan-source-link")[1].click();
  check(sel("#plan-source-3").open && !metricSource.open, "link the second node to its own original evidence");
  const exportButton = sel("#plan-export");
  const exportResult = sel("#plan-export-result");
  exportButton.click(); exportButton.click();
  const write = window.replayReads.shift();
  check(exportButton.disabled && write.name === "export_research_report" && write.taskId === planFixture.task_id &&
    write.projectPath === history.state.project.path && write.sessionId === window.KagentChat.sessionId &&
    !window.replayReads.length, "export exactly once for the visible task, project and session");
  write.reject("文件夹只读"); await settle();
  check(!exportButton.disabled && exportResult.textContent.includes("文件夹只读"), "surface write errors and allow retry");
  exportButton.click();
  const deliveredPath = history.state.project.path + "/reports/research-delivery.md";
  const evidencePath = history.state.project.path + "/reports/research-evidence.html";
  window.replayReads.shift().resolve({path:deliveredPath,evidence_path:evidencePath,sha256:"c".repeat(64)}); await settle();
  check(exportResult.textContent.includes(deliveredPath) && exportResult.textContent.includes(evidencePath) &&
    !exportResult.querySelector("a"), "display the Markdown and offline evidence paths returned by the exporter");
  check(items.querySelectorAll(".plan-source-link").length === 2,
    "copied step headings and identical numeric lines inside untrusted output are never report references");
  [...items.querySelectorAll(".plan-source-link")].find(button => button.textContent === metricLine).click();
  check(metricSource.open && metricSource.textContent.includes("op-a") && metricSource.textContent.includes("待核验 · 缺少 F1") &&
    metricSource.textContent.includes("<img>error") && !metricSource.querySelector("img") && metricSource.textContent.includes("[1, 9)") &&
    metricSource.textContent.includes("中段省略 2 条"), "a reported measurement opens its own receipt, original fields, log offsets and verification checklist");
  input.focus();
  const composeBox = input.getBoundingClientRect();
  check(document.activeElement === input && historyDialog.getBoundingClientRect().bottom <= composeBox.top + 1,
    "the open task inspector leaves the live chat composer interactive");
  const answerField = sel("#plan-answer");
  check(sel("#plan-rounds").textContent.includes("2 / 9") && sel("#plan-question").textContent === "指标单位是什么？",
    "show the persisted round budget and the current research question");
  answerField.value = "百分数";
  answerField.dispatchEvent(new Event("input"));
  sel("#task-history-reload").click();
  window.replayReads.shift().resolve(planFixture); await settle();
  check(answerField.value === "百分数", "same-revision refresh preserves an unsent clarification");
  sel("#plan-answer-form").requestSubmit();
  const submitAnswer = window.replayReads.shift();
  check(submitAnswer.name === "answer_research_question" && submitAnswer.taskId === "research-one" &&
    submitAnswer.expectedRevision === 4 && submitAnswer.answer === "百分数", "bind clarification to the displayed plan revision");
  submitAnswer.resolve(); await settle();
  const answered = {...planFixture, decision:{...planFixture.decision,revision:5,status:"ready",question:null}};
  window.replayReads.shift().resolve(answered); await settle();
  check(sel("#plan-answer-form").hidden && answerField.value === "", "close the answered question after its receipt");
  const pause = sel("#plan-pause");
  async function readUpdatedPlan(request, plan) {
    request.resolve(); await settle();
    window.replayReads.shift().resolve(plan); await settle();
  }
  pause.click();
  const pauseRequest = window.replayReads.shift();
  check(pauseRequest.name === "control_research_plan" && pauseRequest.taskId === "research-one" &&
    pauseRequest.expectedRevision === 0 && pauseRequest.action === "pause" && /^[\da-f-]{36}$/i.test(pauseRequest.requestId),
    "pause uses the intervention revision, independently of model decisions");
  const paused = {...answered,control:{state:"paused",revision:1,events:[{revision:1,action:"pause",text:"",at_ms:0}]}};
  await readUpdatedPlan(pauseRequest,paused);
  check(!sel("#plan-resume").hidden && pause.hidden && sel("#plan-control-state").textContent === "已暂停" && metricSource.open,
    "a paused task retains expanded sources and offers resume");
  const note = sel("#plan-note");
  sel("#plan-note-box").open = true;
  note.value = "仅使用测试集 <img>"; note.dispatchEvent(new Event("input"));
  sel("#plan-note-form").requestSubmit();
  const supplement = window.replayReads.shift();
  check(supplement.expectedRevision === 1 && supplement.action === "supplement" && supplement.text === note.value,
    "supplement carries the current task conditions");
  supplement.reject("连接中断"); await settle();
  window.replayReads.shift().resolve(paused); await settle();
  check(!sel("#plan-control-error").hidden && note.value === supplement.text, "an ambiguous response preserves the editable note");
  sel("#plan-note-form").requestSubmit();
  const retryNote = window.replayReads.shift();
  check(retryNote.requestId === supplement.requestId, "retrying an identical supplement reuses its mutation identity");
  const withNote = {...answered,control:{state:"paused",revision:2,events:[...paused.control.events,
    {revision:2,action:"supplement",text:supplement.text,at_ms:100}]}};
  await readUpdatedPlan(retryNote,withNote);
  check(sel("#plan-audit").textContent.includes(supplement.text) && !sel("#plan-audit").querySelector("img") && note.value === "",
    "the persisted intervention ledger renders the exact supplied text safely");
  sel("#plan-resume").click();
  const resumed = {...withNote,control:{...withNote.control,state:"active",revision:3}};
  const resume = window.replayReads.shift();
  check(resume.action === "resume" && resume.expectedRevision === 2, "resume the same persisted plan revision");
  await readUpdatedPlan(resume,resumed);
  type("任务结果 research-one");
  sel("#chat-send").click();
  const ongoingChat = window.chatRequests.shift();
  check(ongoingChat.question === "任务结果 research-one" && historyDialog.open,
    "chat can send a task command while the research inspector stays open");
  ongoingChat.complete({user:ongoingChat.question,answer:"实验待核验",action:"job_report",mode:"local",evidence:[]});
  await settle();
  const chatRefresh = window.replayReads.shift();
  check(chatRefresh.name === "research_plan" && chatRefresh.taskId === "research-one", "a chat receipt refreshes the inspected plan immediately");
  const jobsAfterChat = window.jobChecks.shift();
  check(jobsAfterChat, "the task query also refreshes the live job list");
  jobsAfterChat.resolve([task,peer,followup]);
  chatRefresh.resolve(resumed); await settle();
  const taskModel = sel("#plan-model");
  taskModel.value = Array.from(taskModel.options).find(option => JSON.parse(option.value).provider === "local").value;
  taskModel.dispatchEvent(new Event("change"));
  sel("#plan-model-form").requestSubmit();
  const switchModel = window.replayReads.shift();
  check(switchModel.name === "select_research_model" && switchModel.taskId === "research-one" &&
    switchModel.expectedRevision === 5 && switchModel.selection.provider === "local", "switch the selected task's model at its current revision");
  sel("#plan-cancel").click();
  check(!sel("#plan-cancel-review").hidden && !window.replayReads.length, "show the cancellation target before committing");
  sel("#plan-cancel-confirm").click();
  const cancel = window.replayReads.shift();
  check(cancel.action === "cancel" && cancel.expectedRevision === 3, "cancel the current task only");
  const cancelling = {...resumed,steps:resumed.steps.map(s => s.ordinal===2 ? {...s,state:"unknown",operation:"op-a"} : s),
    control:{...resumed.control,revision:4,state:"cancelling"}};
  await readUpdatedPlan(cancel,cancelling);
  check(sel("#plan-control-state").textContent === "取消待确认" && sel("#plan-control-detail").textContent.includes("node-a · op-a") &&
    sel("#plan-pause").hidden && sel("#plan-resume").hidden, "unconfirmed cancellation still shows the original node and operation");
  sel("#task-history-reload").click();
  window.replayReads.shift().resolve({...cancelling,control:{...cancelling.control,state:"cancelled",revision:5}}); await settle();
  check(sel("#plan-control-state").textContent === "已取消" && !sel("#plan-audit").hidden && !sel("#plan-sources").hidden &&
    sel("#plan-note-box").hidden, "confirmed cancellation keeps provenance and permits no new interventions");
  exportButton.click();
  const oldExport = window.replayReads.shift();
  window.OmicFlowTasks.open("archived-plan",true);
  window.replayReads.shift().resolve({...answered,task_id:"archived-plan",project:"another project",control:{state:"active",revision:3,sealed:true,events:[]}});
  await settle();
  oldExport.resolve({path:"stale.md",sha256:"d".repeat(64)}); await settle();
  check(exportButton.disabled && !exportResult.textContent.includes("stale.md") && exportResult.textContent.includes("所属项目"),
    "prevent cross-project export and suppress a late delivery from the previous task");
  check(sel("#plan-pause").hidden && sel("#plan-cancel").hidden && sel("#plan-note-box").hidden && sel("#plan-model-save").disabled &&
    sel("#plan-control-state").textContent === "已验收", "an accepted archived plan is read-only");
  sel("#task-history-back").click();
  switchModel.resolve(); await settle();
  window.replayReads.shift().resolve({tasks:[{id:dispatch.requestId,workdir:"/experiment",host_count:2,step_count:2,operation_count:4,succeeded:1,failed:0,uncertain:1}],has_more:false});
  await settle();
  items.querySelector("button").click();
  const firstReplay = window.replayReads.shift();
  check(firstReplay.name === "task_replay" && firstReplay.taskId === dispatch.requestId && firstReplay.page === 1, "replay the selected task identity");
  const replayPage = {task_id:dispatch.requestId,page:1,pages:2,total_events:9,phase:"待核实",steps:2,
    accepted:1,expected:4,has_baseline:true,issue:null,phase_note:"等待远端回执",events:[{step:1,host:"node-a",
      operation:"op-01",state:"已完成",source:"旧版快照",workdir:"/<img>",timestamp:null,exit_code:0}]};
  firstReplay.resolve(replayPage); await settle();
  check(items.textContent.includes("原始时间未知") && items.textContent.includes("退出码 0") && !items.querySelector("img") &&
    sel("#task-history-summary").textContent.includes("等待远端回执"), "show the actual baseline and escaped event values");
  sel("#task-history-next").click();
  const delayed = window.replayReads.shift();
  check(delayed.page === 2, "read next page without another dispatch");
  sel("#task-history-back").click();
  const back = window.replayReads.shift();
  delayed.resolve({...replayPage, page:2}); back.reject("读取失败"); await settle();
  check(!items.children.length && sel("#task-history-summary").textContent.includes("读取失败"), "ignore late replay results after returning to list");
  sel("#task-history-reload").click();
  window.replayReads.shift().resolve({tasks:[],has_more:false}); await settle();
  check(sel("#task-history-summary").textContent.includes("还没有") && sel("#task-history-next").disabled, "retry an empty task list");
  sel("#task-history-close").click();
  jobs.querySelector(".receipt-replay").click();
  const directReplay = window.replayReads.shift();
  check(directReplay.taskId === dispatch.requestId && directReplay.page === 1, "open history directly from live receipt");
  directReplay.resolve(replayPage); await settle();
  sel("#task-history-close").click();
  const showResult = jobs.querySelector(".receipt-result");
  check(showResult && showResult.getAttribute("aria-label").includes(dispatch.requestId),
    "the receipt group offers a result query for its logical task ID");
  showResult.click();
  check(input.value === "任务结果：" + dispatch.requestId && document.activeElement === input &&
    !window.chatRequests.length, "a receipt inserts the whole task query without sending");
  type("");
  check(jobs.querySelector('[data-operation="op-02"] summary').textContent.includes("136 条"),
    "show all observed findings on collapsed receipt even after its error leaves the terminal tail");
  const evidence = jobs.querySelector('[data-operation="op-01"] details');
  check(evidence, "receipt should let the user open evidence for one operation");
  evidence.querySelector("summary").click();
  await settle();
  check(window.evidenceChecks.length === 1 && window.evidenceChecks[0].operation === "op-01",
    "request evidence for the selected operation only");
  window.evidenceChecks.shift().resolve({status:"tracking",detail:"",dropped:2, findings:[
    {stream:"stderr", offset:9,end:29,kind:"diagnostic",text:"<img src=x>"}]});
  await settle();
  check(evidence.textContent.includes("采集中") && evidence.textContent.includes("2 条") &&
    evidence.textContent.includes("stderr") && evidence.textContent.includes("[9, 29)") &&
    evidence.textContent.includes("<img src=x>") && !evidence.querySelector("img"), "byte range and literal evidence");
  const deadline = Date.now() + 6000;
  while (!window.jobChecks.length && Date.now() < deadline) await new Promise(resolve => setTimeout(resolve, 30));
  check(window.jobChecks.length === 1, "poll again after completion");
  window.jobChecks.shift().resolve([{...task, state:"failed", exit_code:7}, peer, {...followup, state:"blocked"}]);
  await settle();
  check(jobs.textContent.includes("前置失败，未启动"), "report a blocked successor without an exit code");
  check(window.evidenceChecks.length === 1 && window.evidenceChecks[0].operation === "op-01",
    "job completion still polls open incomplete evidence");
  window.evidenceChecks.shift().resolve({status:"complete", detail:"", dropped:0, findings:[]});
  await settle();
  check(evidence.textContent.includes("采集完成") && evidence.textContent.includes("尚无关键输出"), "complete empty evidence");
  check(jobs.textContent.includes("失败") && jobs.textContent.includes("退出码 7") &&
    input.getBoundingClientRect().bottom <= innerHeight && log.offsetHeight > 0,
    "closing receipt does not cover conversation or input");
  sel("#chat-clear").click();
  sel("#chat-cancel-clear").click();
  check(window.clearCount === 0 && log.querySelectorAll(".chat-turn").length === 4, "cancel clear preserves history including the in-panel task query");
  sel("#chat-clear").click();
  sel("#chat-do-clear").click();
  await settle();
  check(window.clearCount === 1 && !window.turns.length && !log.querySelector(".chat-turn") &&
    log.offsetHeight > 0 && jobs.textContent.includes("op-02") && jobs.textContent.includes("op-01"),
    "clearing preserves the conversation area and every receipt needed by the active request");
  check(jobs.querySelector(".receipt-question").textContent.includes(dispatch.requestId) &&
    !jobs.querySelector(".receipt-question").textContent.includes(dispatch.question) &&
    jobs.querySelector(".receipt-result").dataset.draft === "任务结果：" + dispatch.requestId,
    "after clear the active task stays addressable by ID and its old prompt stays cleared");
  window.jobChecks.shift().resolve([]);
  await settle();
  check(!sel("#chat-empty").hidden && jobs.hidden, "an empty history with no job receipts stays visible");
  checkWorkspace("empty conversation and no receipts");
}

async function checkQuickActions() {
  const get = id => document.getElementById(id);
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const check = (ok, why) => { if (!ok) throw Error(why); };
  try {
    await projectDocument();
    const bound = {id:"evidence-review", title:"证据复核", description:"检查来源", builtin:true,
      steps:[{id:"read",title:"阅读",instructions:"核对所给材料",depends_on:[],specialist_id:null}]};
    const invoke = window.__TAURI__.core.invoke;
    window.__TAURI__.core.invoke = (name,args) => {
      if (name === "list_workflow_templates") return Promise.resolve([bound]);
      if (name === "list_specialists") return Promise.resolve([]);
      return invoke(name,args);
    };
    window.KagentNavigation.openWorkspace();
    window.KagentSettings.open("quick-actions"); await tick();
    const rows = get("quick-actions-list");
    get("quick-actions-add").click();
    const row = rows.lastElementChild;
    const name = row.querySelector('input[type="text"]');
    name.value = "复核这段"; name.dispatchEvent(new Event("input"));
    [...row.querySelectorAll("button")].find(b => b.textContent === "打开工作流").click();
    await tick();
    check(get("wf-title").value === bound.title && !get("wf-title").closest("section[data-settings-section]").hidden,
      "open the bound stable workflow ID in its editor");
    window.KagentSettings.open("quick-actions"); await tick();
    [...rows.lastElementChild.querySelectorAll("button")].find(b => b.textContent === "上移").click();
    get("quick-actions-save").click(); await tick();
    get("quick-actions-reload").click(); await tick();
    check(rows.children.length === 2 && rows.firstElementChild.querySelector("input").value === "复核这段" &&
      rows.firstElementChild.querySelector("select").value === bound.id, "save and reopen a named and ordered workflow binding");
    get("settings-back").click();

    const log = get("chat-log");
    const paragraph = document.createElement("p");
    paragraph.textContent = "graph methods";
    log.append(paragraph);
    function selectText() {
      const range = document.createRange(); range.selectNodeContents(paragraph);
      const selection = window.getSelection();
      selection.removeAllRanges(); selection.addRange(range);
      log.dispatchEvent(new MouseEvent("contextmenu", {bubbles:true,cancelable:true,clientX:100,clientY:120}));
      return get("selection-actions");
    }
    let menu = selectText();
    check(!menu.hidden && [...menu.children].map(b => b.textContent).join() === "复核这段,调研文献", "show enabled actions in saved order");
    menu.firstElementChild.click(); await tick();
    check(get("chat-assistant-chip").textContent.includes(bound.title) && !get("chat-assistant-chip").hidden &&
      get("chat-question").value === "graph methods", "attach the bound workflow and selection to the current composer");
    get("chat-question").value = "原有草稿";
    selectText().lastElementChild.click(); await tick();
    check(get("chat-assistant-chip").hidden && get("chat-question").value === "调研文献：graph methods\n原有草稿" &&
      !window.chatRequests.length, "built-in research preserves the selection and draft for review without sending");
    window.KagentSettings.open("quick-actions"); await tick();
    rows.firstElementChild.querySelector('input[type="checkbox"]').click();
    get("quick-actions-save").click(); await tick();
    get("settings-back").click();
    menu = selectText();
    check(menu.childElementCount === 1 && menu.firstElementChild.textContent === "调研文献", "disabled actions leave the selection menu");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
}

async function checkQuickWorkflowChat() {
  const get = id => document.getElementById(id);
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const check = (ok, why) => { if (!ok) throw Error(why); };
  const template = {id:"user-review", title:"交叉审读", description:"", builtin:false, steps:[
    {id:"review",title:"审读",instructions:"指出证据缺口",depends_on:[],specialist_id:null},
  ]};
  const invoke = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = (name,args) => {
    if (name === "quick_action_list") return Promise.resolve([
      {id:"research-literature",label:"调研文献",enabled:true,workflow_id:null},
      {id:"saved-quick-action",label:"审读选段",enabled:true,workflow_id:template.id},
    ]);
    if (name === "list_workflow_templates") return Promise.resolve([structuredClone(template)]);
    return invoke(name,args);
  };
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace();
    await window.KagentModels.configure({provider:"deepseek",model:"deepseek-chat"});
    window.KagentSettings.open("quick-actions"); await tick();
    get("settings-back").click();
    const log = get("chat-log"), question = get("chat-question");
    question.value = "保留原草稿"; question.dispatchEvent(new Event("input"));
    const source = document.createElement("p");
    source.textContent = "比较两组的观察值"; log.append(source);
    const range = document.createRange(); range.selectNodeContents(source);
    const selection = window.getSelection(); selection.removeAllRanges(); selection.addRange(range);
    log.dispatchEvent(new MouseEvent("contextmenu", {bubbles:true,cancelable:true,clientX:100,clientY:120}));
    [...get("selection-actions").children].find(button => button.textContent === "审读选段").click(); await tick();
    check(get("chat-assistant-chip").textContent.includes(template.title) &&
      question.value === "保留原草稿\n\n比较两组的观察值" && !window.chatRequests.length,
      "custom action prepares an editable workflow attachment with the draft and selected text");
    question.value += "\n说明限制"; question.dispatchEvent(new Event("input"));
    const material = question.value;
    get("chat-form").requestSubmit(); await tick();
    const req = window.chatRequests.at(-1);
    check(req?.workflowId === template.id && !req.specialistId && req.question === material && question.value === "",
      "an explicit send uses the linked workflow ID and the user's edited material");
    req.complete({user:req.question,answer:"完成",action:"research",mode:"model",evidence:[]}); await tick();
    await fetch("/report", {method:"POST",body:"ok"});
  } catch (error) { await fetch("/report", {method:"POST",body:String(error.stack || error)}); }
}

async function checkSettingsNavigation() {
  const check = (ok, why) => { if (!ok) throw Error(why); };
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace();
    window.KagentSettings.open();
    const rail = document.querySelector(".settings-rail");
    const groups = [...rail.querySelectorAll("nav > [role=group]")];
    const routes = [
      ["基础偏好", "general", "agent", "appearance"],
      ["AI 配置", "models", "quick-actions", "literature", "memory"],
      ["工具与连接", "skills", "mcp"],
      ["系统与资源", "servers", "reports", "updates"],
    ];
    const pages = [...document.querySelectorAll("[data-settings-section]")].map(page => page.dataset.settingsSection);
    const tabs = [...rail.querySelectorAll("[data-settings-tab]")].map(button => button.dataset.settingsTab);
    check(groups.length === routes.length && new Set(tabs).size === tabs.length &&
      tabs.sort().join() === pages.sort().join(), "every settings page has one navigation entry");
    for (const [i, group] of groups.entries()) {
      const [title, ...expected] = routes[i];
      const heading = document.getElementById(group.getAttribute("aria-labelledby"));
      const buttons = [...group.querySelectorAll("[data-settings-tab]")];
      check(group.contains(heading) && heading.textContent.trim() === title &&
        expected.every(id => buttons.some(button => button.dataset.settingsTab === id)), "settings group " + title);
      for (const button of buttons) {
        button.focus();
        check(button.tagName === "BUTTON" && button.tabIndex === 0 && document.activeElement === button,
          "keyboard focus reaches " + button.dataset.settingsTab);
        const box = button.getBoundingClientRect();
        check(button.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2)),
          "focused navigation item scrolls into view: " + button.dataset.settingsTab);
        button.click();
        const selected = document.querySelectorAll("[data-settings-section]:not([hidden])");
        check(selected.length === 1 && selected[0].dataset.settingsSection === button.dataset.settingsTab &&
          button.getAttribute("aria-current") === "page", "navigation opens " + button.dataset.settingsTab);
      }
    }
    check(rail.scrollTop > 0, "the final group is reachable by scrolling the narrow settings rail");
    const search = document.getElementById("settings-search");
    search.focus();
    search.value = "font";
    search.dispatchEvent(new Event("input", {bubbles:true}));
    check(rail.querySelector('[data-result-tab="appearance"]') && !document.querySelector('[data-settings-section="updates"]').hidden,
      "sidebar search recognizes English aliases and keeps the current form on screen");
    search.value = "迭代";
    search.dispatchEvent(new Event("input", {bubbles:true}));
    search.dispatchEvent(new KeyboardEvent("keydown", {key:"Enter", bubbles:true}));
    check(!document.querySelector('[data-settings-section="agent"]').hidden && !search.value,
      "keyboard search opens the matching settings page across groups");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
}

async function checkCatalogActions() {
  const get = id => document.getElementById(id);
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const check = (ok, why) => { if (!ok) throw Error(why); };
  try {
    await projectDocument();
    const project = {path:"C:\\research\\catalog",name:"catalog"};
    window.extensions.skill_details[0].research = true;
    window.KagentNavigation.openWorkspace(project);
    window.KagentSettings.open("skills"); await tick();
    check(get("extensions-skills-totals").textContent.includes("6/6") &&
      get("extensions-skills-list").textContent.includes("已声明科研用途"), "show confirmed built-in and project capabilities");
    const search = get("extensions-skills-query");
    search.value = "对话指令";
    search.dispatchEvent(new Event("input"));
    check(get("extensions-skills-matches").textContent === "匹配 4 项", "search by the supported invocation method");
    const row = get("extension-paper-close-reading").closest("article");
    row.querySelector("summary").click();
    check(row.querySelector("details").open && row.querySelector("code").textContent.includes("paper-close-reading/SKILL.md") &&
      row.textContent.includes("论文精读："), "inspect the embedded source and exact command");
    document.querySelector('[data-disable-visible="skills"]').click(); await tick();
    check(!get("extension-paper-close-reading").checked && get("extension-search-strategy").checked &&
      get("extensions-skills-totals").textContent.includes("2/6"), "bulk changes apply to matching built-in skills only");
    document.querySelector('[data-settings-tab="mcp"]').click(); await tick();
    check(get("extensions-mcp-totals").textContent.includes("13/13") &&
      get("extensions-mcp-list").textContent.includes("项目清单声明") && get("extensions-project").textContent === project.path,
      "show the selected project manifest and its independent connector catalog");
    window.extensionWrite = () => Promise.reject("磁盘不可用");
    document.querySelector('[data-disable-visible="mcp"]').click(); await tick();
    check(get("extensions-mcp-totals").textContent.includes("13/13") && get("extension-pubmed").checked &&
      get("extensions-mcp-preference-error").textContent.includes("磁盘不可用"), "restore confirmed catalog state on a failed batch");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
}

async function checkRemoteAccess() {
  const get = key => document.getElementById("remote-" + key);
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const check = (ok,why) => { if (!ok) throw Error(why); };
  try {
    await projectDocument();
    const project = {name:"远程研究",path:"C:\\lab\\remote"};
    const invoke = window.__TAURI__.core.invoke;
    let state = {running:false}, request, generation = 0;
    window.__TAURI__.core.invoke = async (name,args) => {
      if (name === "project_list") return [project];
      if (name === "remote_access_status") return {...state};
      if (name === "remote_access_stop") return (state = {running:false});
      if (name === "remote_access_start") {
        request = args;
        state = {running:true,port:44888,project_name:project.name,session_id:args.sessionId,
          model:null,allow_questions:args.allowQuestions,public_origin:args.publicOrigin};
      }
      if (name === "remote_access_start" || name === "remote_access_rotate") {
        return {...state,pairing_url:"http://127.0.0.1:44888/#fixture-" + ++generation};
      }
      return invoke(name,args);
    };
    window.KagentNavigation.openWorkspace(project);
    window.KagentSettings.open("remote-access"); await tick();
    check(!get("ask").checked && get("project").value===project.path && get("session").value==="1",
      "default to read-only access and show the chosen project and session");
    get("start").click(); await tick();
    check(request?.projectPath===project.path && request.sessionId===1 && request.port===0 && !request.allowQuestions &&
      !get("control").hidden && get("link").type==="password" && get("link").value.endsWith("fixture-1"),
      "send the concrete scope and mask the freshly minted pairing link");
    get("show").click();
    check(get("link").type==="text", "deliberately reveal a link for pairing");
    get("rotate").click(); await tick();
    check(get("link").value.endsWith("fixture-2") && get("link").type==="password",
      "rotation replaces the link and masks the replacement");
    window.KagentSettings.open("general"); await tick();
    check(get("link").value==="", "leaving settings clears the revealed secret");
    window.KagentSettings.open("remote-access"); await tick();
    check(!get("control").hidden && get("copy").disabled, "active status does not reveal a past pairing code");
    get("stop").click(); await tick();
    check(get("control").hidden && !get("start").disabled && !get("link").value,
      "stopping access restores the editable scope and discards the code");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch(error) {
    await fetch("/report",{method:"POST",body:String(error.stack||error)});
  }
}

async function checkExtensionStartup() {
  const kinds = ["mcp", "skills"];
  const count = kind => document.getElementById("sidebar-" + kind + "-count");
  const counts = (mcp, skills) => count("mcp").textContent === mcp && count("skills").textContent === skills;
  const reads = window.extensionPreferenceReads;
  const settle = () => new Promise(resolve => setTimeout(resolve, 0));
  async function waitFor(check, label) {
    const deadline = Date.now() + 3000;
    while (!check() && Date.now() < deadline) await new Promise(resolve => setTimeout(resolve, 10));
    if (!check()) throw Error(label);
  }
  const check = (result, label) => { if (!result) throw Error(label); };
  try {
    await projectDocument();
    check(reads.length === 1, "startup begins one global extension preference read");
    window.KagentNavigation.openWorkspace();
    check(counts("—", "—") && !window.extensionQueries.length, "workspace without a project keeps unconfirmed counts pending");
    const mcpQuery = document.getElementById("extensions-mcp-query");
    const mcpMatches = document.getElementById("extensions-mcp-matches");
    mcpQuery.value = "PubMed";
    mcpQuery.dispatchEvent(new Event("input", {bubbles:true}));
    check(mcpMatches.textContent === "正在读取清单…", "defer an empty search result until the catalog is known");

    const path = "C:\\research\\empty";
    window.extensions = {skills:[], mcp:[], skills_error:null, mcp_error:null};
    window.KagentNavigation.openWorkspace({name:"empty", path});
    await settle();
    check(reads.length === 1 && window.extensionQueries[0] === path && counts("—", "—"),
      "an empty project's confirmed inventory cannot turn pending global entries into zero");
    reads[0].reject("模拟启动设置暂不可用");
    await settle();
    check(counts("!", "!") && kinds.every(kind => count(kind).title.includes("模拟启动设置暂不可用")),
      "both sidebar groups explain a failed initial global read");
    check(mcpMatches.textContent === "已读取的清单中没有匹配项" &&
      !document.getElementById("extensions-mcp-global").hidden,
      "an initial catalog read failure leaves the diagnostic and retry controls available in filtered results");

    await waitFor(() => reads.length === 2, "global preferences retry with project auto-refresh disabled");
    reads[1].resolve();
    await settle();
    check(mcpMatches.textContent === "匹配 1 项", "a successful retry fulfills a pending search");
    mcpQuery.value = "";
    mcpQuery.dispatchEvent(new Event("input", {bubbles:true}));
    check(counts("13", "6") && window.extensionQueries.length === 1,
      "retry restores thirteen scientific MCPs and six skills without refreshing the project");

    document.querySelector('[data-library="settings"]').click();
    document.querySelector('[data-settings-tab="mcp"]').click();
    check(reads.length === 3, "opening MCP settings refreshes global preferences");
    reads[2].reject("模拟后续读取失败");
    await settle();
    document.getElementById("settings-back").click();
    document.querySelector('[data-library="mcp"]').click();
    check(counts("13", "6"), "a failed refresh keeps the last confirmed counts");
    document.getElementById("library-retry-extensions").click();
    check(reads.length === 4 && window.extensionQueries.length === 1,
      "sidebar retry reads global preferences independently of project inventory");
    reads[3].resolve();
    await settle();
    document.getElementById("library-close").click();

    document.querySelector('[data-library="settings"]').click();
    for (const kind of kinds) {
      document.querySelector('[data-settings-tab="' + kind + '"]').click();
      reads.at(-1).resolve();
      await settle();
      for (const input of document.querySelectorAll('[data-settings-section="' + kind + '"] [data-extension-id]')) {
        input.click();
        await settle();
      }
    }
    check(counts("0", "0"), "with every built-in explicitly off and empty project lists, both counts are zero");

    document.getElementById("settings-back").click();
    window.extensions = {skills:["project-reading"], mcp:["project-index"], skills_error:null, mcp_error:null};
    document.querySelector('[data-library="mcp"]').click();
    await settle();
    check(counts("0", "0") && window.extensionQueries.length === 1, "opening the sidebar respects paused project scanning");
    const refresh = [...document.querySelectorAll("#library-body button")].find(button => button.textContent === "刷新清单");
    refresh.click();
    await settle();
    check(counts("1", "1") && window.extensionQueries.length === 2 && reads.length === 6,
      "a manual project refresh adds project entries without altering saved global switches");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
}

async function checkCollapsedTerminalScroll() {
  const check = (condition, message) => { if (!condition) throw Error(message); };
  const settle = () => new Promise(resolve => setTimeout(resolve, 0));
  const atEnd = screen => screen.scrollTop > 0 && screen.scrollHeight - screen.clientHeight - screen.scrollTop <= 2;
  const host = "scroll-fixture";
  const path = "C:\\Research\\Terminal";
  const output = (count, label) => Array.from({length:count}, (_, index) => `${label} ${index + 1}`).join("\n");
  async function deliver(id, count) {
    const index = window.requests.findIndex(item => item.host === host);
    check(index >= 0, "the host has a pending terminal snapshot");
    window.requests.splice(index, 1)[0].resolve([{operation_id:id, session:id, workdir:"/work", command:"test", screen:output(count, id)}]);
    await settle();
  }
  try {
    window.setLocalConsoleEntry(path, {id:1, source:"powershell", command:"test", state:"succeeded", output:output(180, "local")});
    window.turns.push({user:"输出研究记录", answer:output(180, "结果"), mode:"local", evidence:[]});
    window.KagentNavigation.openWorkspace({name:"Terminal", path});
    document.querySelector("#chat-reload").click();
    check(!await window.KagentFleet.connectHost(host, "/work/helper.py"), "connect the fixture host");
    await settle();
    const toggle = document.querySelector("#app-tools-toggle");
    const remote = document.querySelector(`[aria-label="${host}"] .screen`);
    const local = document.querySelector("#local-output");
    const log = document.querySelector("#chat-log");
    log.scrollTop = log.scrollHeight;
    check(atEnd(log), "the long conversation starts scrolled to the end");
    check(!remote.getClientRects().length && !window.requests.length,
      "adding a collapsed terminal does not start SSH polling");
    openTerminalTools();
    check(atEnd(local), "opening the local terminal follows the newest hidden output");
    window.KagentFleet.showTerminal(host);
    await deliver("first-job", 180);
    check(atEnd(remote), "opening the remote terminal follows the newest hidden output");
    check(atEnd(log), "opening terminals keeps the latest message visible when the transcript was already at the end");
    remote.scrollTop = 36;
    toggle.click();
    refresh(panels.get(host));
    check(!window.requests.length, "a refresh while collapsed does not contact the host");
    toggle.click();
    await deliver("first-job", 200);
    check(remote.scrollTop === 36, "reopening the same job restores the user's manual scroll position");
    toggle.click();
    window.KagentFleet.showTerminal(host);
    await deliver("second-job", 220);
    check(atEnd(remote) && document.activeElement === remote, "the terminal shortcut reveals and follows a new job");
    Object.defineProperty(document, "hidden", {configurable:true, value:true});
    document.dispatchEvent(new Event("visibilitychange"));
    refresh(panels.get(host));
    check(!window.requests.length, "a hidden window pauses SSH even with a terminal selected");
    delete document.hidden;
    document.dispatchEvent(new Event("visibilitychange"));
    await deliver("second-job", 230);
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) { await fetch("/report", {method:"POST", body:String(error.stack || error)}); }
}

async function runConsoleRegression(windowSize, scenario = exercise) {
  const exe = resolveTestBrowser();
  const ui = path.join(__dirname, "../ui");
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "kagent-browser-test-"));
  let finish;
  const result = new Promise(resolve => { finish = resolve; });
  const server = http.createServer((req, res) => {
    if (req.url === "/report" && req.method === "POST") {
      let body = "";
      req.on("data", chunk => { body += chunk; });
      req.on("end", () => { res.end(); finish(body); });
    } else if (req.url === "/fixtures/workflow-templates") {
      res.setHeader("Content-Type", "application/json; charset=utf-8");
      res.end(fs.readFileSync(path.join(__dirname, "../src/agent/templates/builtins.json")));
    } else if (req.url === "/") {
      res.setHeader("Content-Type", "text/html; charset=utf-8");
      const html = fs.readFileSync(path.join(ui, "index.html"), "utf8");
      res.end(html.replace("<head>", `<head><script>(${mockTransport})(${scenario === checkExtensionStartup}); ${projectDocument}; ${checkWorkspace}; ${openTerminalTools}; ${checkProjectHome}; ${checkFirstRun}; ${checkSidebar}; ${checkResearchSettings}; ${checkSoftwareUpdates}; ${checkModelSettings}; ${checkReopenedPubmedRetry}; ${checkCitationRoundTrip}; ${checkResearchAnswerLayout}; ${exerciseChat}; document.addEventListener('DOMContentLoaded',${scenario});</script>`));
    } else {
      const asset = new URL(req.url, "http://localhost").pathname.slice(1);
      const file = path.resolve(ui, asset);
      const mime = {".html": "text/html; charset=utf-8", ".css": "text/css", ".js": "text/javascript",
        ".svg": "image/svg+xml"}[path.extname(file)];
      if (mime && file.startsWith(ui + path.sep) && fs.statSync(file, {throwIfNoEntry: false})?.isFile()) {
        res.setHeader("Content-Type", mime);
        res.end(fs.readFileSync(file));
      } else {
        res.writeHead(404);
        res.end();
      }
    }
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  const child = spawn(exe, ["--headless", "--disable-gpu", "--no-first-run", `--window-size=${windowSize}`,
    "--disable-background-networking", `--user-data-dir=${profile}`, `http://127.0.0.1:${server.address().port}/`],
  {stdio: "ignore", windowsHide: true});
  const closed = new Promise(resolve => child.once("close", (code) => {
    finish("Browser exited before reporting, code " + code);
    resolve();
  }));
  child.on("error", err => finish(String(err)));
  const timer = setTimeout(() => finish("Timed out waiting for browser"), 25000);
  try {
    assert.equal(await result, "ok");
  } finally {
    clearTimeout(timer);
    child.kill();
    await closed;
    server.closeAllConnections();
    server.close();
    const resolvedProfile = fs.realpathSync(profile);
    if (path.dirname(resolvedProfile) === fs.realpathSync(os.tmpdir()) &&
      path.basename(resolvedProfile).startsWith("kagent-browser-test-")) {
      await fs.promises.rm(resolvedProfile, {recursive:true, force:true, maxRetries:15, retryDelay:200});
    }
  }
}

test("desktop console keeps docked terminals and Agent chat interactive", () => runConsoleRegression("1200,820"));
test("narrow console switches between full-width terminals and the Agent composer", () => runConsoleRegression("580,720"));
test("custom quick action attaches the bound workflow and selected text to a normal chat send", () =>
  runConsoleRegression("720,800", checkQuickWorkflowChat));
test("minimum window keeps conversation, task receipts and composer in view", () => runConsoleRegression("560,440"));
test("study archive keeps old evidence and rejects stale responses", () =>
  runConsoleRegression("960,820", require("./study-archive.cjs")));
test("study discovery connects the public search and an eligible locked pair", () =>
  runConsoleRegression("960,820", require("./study-discovery.cjs")));
test("study verification traces plotted effects, imports and corrections on a narrow screen", () =>
  runConsoleRegression("560,600", require("./study-validation.cjs")));
test("voice dialogue keeps drafts private and reads the spoken citation", () =>
  runConsoleRegression("960,820", require("./voice-dialogue.cjs")));
for (const size of ["560,440", "1200,820"]) {
  test("research desk links scoped evidence to a human journal at " + size, () =>
    runConsoleRegression(size, require("./research-desk.cjs")));
  test("new research chat opens editable questions and project materials at " + size, () =>
    runConsoleRegression(size, require("./chat-welcome.cjs")));
}
test("pending chat clears the composer and restores the exact draft after failure or stop", () =>
  runConsoleRegression("1200,820", require("./composer-draft.cjs")));
test("minimum composer keeps pending messages in the transcript and restores unsent drafts", () =>
  runConsoleRegression("560,440", require("./composer-draft.cjs")));
test("lost experiment replies retain the run ID across model changes", () =>
  runConsoleRegression("1200,820", require("./experiment-retry.cjs")));
test("external session changes bind the transcript and model before clearing or sending", () =>
  runConsoleRegression("1200,820", require("./external-session.cjs")));
test("composer Add opens project files, assistants, history and editable examples", () =>
  runConsoleRegression("1200,820", require("./composer-add.cjs")));
test("minimum window keeps the composer Add submenus visible and keyboard accessible", () =>
  runConsoleRegression("560,440", require("./composer-add.cjs")));
test("composer stages removable local imports and SSH references until explicit send", () =>
  runConsoleRegression("1200,820", require("./composer-files.cjs")));
test("compact composer returns from Files with paths and restores them per draft", () =>
  runConsoleRegression("560,440", require("./composer-files.cjs")));
test("collapsed terminals keep the latest output and preserve manual scrolling", () =>
  runConsoleRegression("1200,820", checkCollapsedTerminalScroll));
test("late SSH registrations preserve the active project, session and connection form", () =>
  runConsoleRegression("1200,820", require("./fleet-connection.cjs")));
test("SSH removal coalesces clicks and targets the original registration across reloads", () =>
  runConsoleRegression("1200,820", require("./fleet-removal.cjs")));
test("desktop language updates settings and home, preserves drafts and survives reload", () =>
  runConsoleRegression("960,720", require("./locale.cjs")));
test("desktop command menus carry out file, edit, view, help and history actions", () =>
  runConsoleRegression("1200,820", require("./app-menu.cjs")));
test("sidebar searches all conversations, creates a session and groups the tools below the list", () =>
  runConsoleRegression("1200,820", require("./sidebar-layout.cjs")));
test("compact sidebar can search and create conversations from the session dialog", () =>
  runConsoleRegression("560,440", require("./sidebar-layout.cjs")));
test("wide tools share a host across tabs and insert file references into the draft", () =>
  runConsoleRegression("1200,820", require("./files-pane.cjs")));
test("compact tools fill the content area and restore the chat on Escape", () =>
  runConsoleRegression("560,440", require("./files-pane.cjs")));
test("workspace tools remember each conversation and project, and restore terminal state after reload", () =>
  runConsoleRegression("1200,820", require("./workspace-tools-memory.cjs")));
test("workspace Research follows citations, failed terminals and report files in the active scope", () =>
  runConsoleRegression("1200,820", require("./workspace-research.cjs")));
for (const size of ["560,640", "1200,820"]) {
  test("research sidebar fits empty and populated conversations at " + size, () =>
    runConsoleRegression(size, require("./research-sidebar-layout.cjs")));
}
test("research artifact provenance returns to the originating task, reply and metrics run", () =>
  runConsoleRegression("1200,820", require("./workspace-artifact-provenance.cjs")));
test("completed experiments derive scoped variants and compare historical outcomes", () =>
  runConsoleRegression("800,800", require("./plan-variants.cjs")));
test("registered scientific experiments run with verified scripts and scoped results", () =>
  runConsoleRegression("800,800", require("./registered-experiments.cjs")));
test("grounded hypotheses compare real run measurements in the original project and chat", () =>
  runConsoleRegression("560,440", require("./hypothesis-plans.cjs")));
test("research citation evidence preserves exact text and safe source fallback", () =>
  runConsoleRegression("1200,820", require("./workspace-citation-evidence.cjs")));
test("claim checks bind a single conclusion, recover history and isolate late results", () =>
  runConsoleRegression("960,820", require("./claim-check.cjs")));
test("Research Context follows the active draft without exposing project instruction text", () =>
  runConsoleRegression("1200,820", require("./research-context.cjs")));
test("sidebar distinguishes unconfirmed extensions from an empty catalog and retries preferences", () =>
  runConsoleRegression("1200,820", checkExtensionStartup));
test("remote browser access binds an explicit session and rotates or revokes its pairing link", () =>
  runConsoleRegression("560,440", checkRemoteAccess));
test("settings catalog shows capability sources and updates matching built-ins in a batch", () =>
  runConsoleRegression("580,720", checkCatalogActions));
test("custom MCP connects and approves research tools for one project", () =>
  runConsoleRegression("680,720", require("./custom-mcp-browser.cjs")));
test("research credentials store replacements without exposing saved values", () =>
  runConsoleRegression("680,700", require("./credentials-browser.cjs")));
test("browser settings control verified literature source opening", () =>
  runConsoleRegression("680,720", require("./browser-settings.cjs")));
test("source link replay shows and copies only confirmed URLs in original order", () =>
  runConsoleRegression("560,440", require("./source-links.cjs")));
test("appearance theme cards persist selection, fonts and imported palettes", () =>
  runConsoleRegression("680,720", require("./appearance.cjs")));
test("minimum appearance window keeps every theme card visible and usable", () =>
  runConsoleRegression("560,440", require("./appearance.cjs")));
test("installed skill packages preview before import and activate per project", () =>
  runConsoleRegression("680,700", require("./packages-browser.cjs")));
test("project budgets persist, inherit application limits and allow per-turn overrides", () =>
  runConsoleRegression("720,800", checkProjectBudgets));
test("workflow history confirms and preserves parallel steps without copying machine details", () =>
  runConsoleRegression("760,780", require("./workflow-history.cjs")));
test("workflow editor saves and runs a specialist graph copied from a built-in template", () =>
  runConsoleRegression("900,760", checkWorkflowEditor));
test("shipped advanced workflows preview their purpose and graph and can be used or copied", () =>
  runConsoleRegression("560,720", require("./workflow-catalogue.cjs")));
test("workflow skill approval is tied to the reviewed draft", () =>
  runConsoleRegression("560,720", require("./workflow-skill.cjs")));
for (const size of ["560,720","1280,820"]) {
  test("all settings pages fit the active theme and viewport at " + size, () =>
    runConsoleRegression(size, require("./settings-layout.cjs")));
}
test("bibliography traces host-recorded citation relations inside each research answer", () =>
  runConsoleRegression("720,800", checkSourceRelations));
test("execution permissions inherit and override by project", () =>
  runConsoleRegression("560,440", require("./project-permissions-ui.cjs")));
test("hooks preview trust and configure real event settings", () =>
  runConsoleRegression("560,440", require("./hooks-ui.cjs")));
test("a narrow bibliography shows the saved retrieval providers for each paper across sessions", () =>
  runConsoleRegression("560,620", checkSourceProviders));

test("database search receipts separate topic searches from citation tracking on a narrow screen", () =>
  runConsoleRegression("560,620", checkDatabaseSearchReceipt));
test("live database searches keep confirmed coverage through completion and interruption", () =>
  runConsoleRegression("560,620", require("./live-database-searches.cjs")));
test("bibliography distinguishes synthesis materials from collected sources across sessions", () =>
  runConsoleRegression("580,720", checkSynthesisMaterials));
test("explicit Crossref reviews mark the scoped bibliography separately from simple searches", () =>
  runConsoleRegression("580,720", checkCrossrefSynthesisMaterials));
test("continue a literature search only from the latest receipt in the active project and session", () =>
  runConsoleRegression("580,720", checkResearchContinuation));
test("read a numbered abstract from its saved bibliography in the active project", () =>
  runConsoleRegression("580,720", checkAbstractReading));
test("minimum window keeps all grouped settings routes and search accessible", () =>
  runConsoleRegression("560,440", checkSettingsNavigation));
test("selected-text quick actions persist ordered workflow bindings and prepare editable research", () =>
  runConsoleRegression("720,800", checkQuickActions));
test("model settings group saved profiles by endpoint and edit the selected profile", () =>
  runConsoleRegression("580,720", checkSavedModelProfiles));
test("specialist editor creates a reusable expert and attaches it to one chat turn", () =>
  runConsoleRegression("580,720", checkSpecialistSettings));
test("project instructions preview and pin per chat", () =>
  runConsoleRegression("560,440", require("./project-context-ui.cjs")));
test("desktop pet settings persist enabled state size and corner", () =>
  runConsoleRegression("680,720", require("./pet.cjs")));
test("model usage drills into project and session receipts", () =>
  runConsoleRegression("560,440", require("./token-usage-detail-ui.cjs")));
test("V2 desktop pet atlas imports validated PNG and WebP from a selected directory", () =>
  runConsoleRegression("680,720", require("./pet-atlas.cjs")));
test("background turn attention preferences persist independently", () =>
  runConsoleRegression("680,720", require("./general-notice.cjs")));
test("global research habits edit and pause independently of project memory", () =>
  runConsoleRegression("560,440", require("./user-habits-ui.cjs")));
test("new project directory defaults reach the create form and native picker", () =>
  runConsoleRegression("680,720", require("./project-directory.cjs")));
test("model API route recovers from conflicts and keeps endpoint reads isolated", () =>
  runConsoleRegression("680,720", require("./model-api-route.cjs")));
test("professional experiment archive verifies live and frozen results", () =>
  runConsoleRegression("760,820", require("./experiment-archive.cjs")));
test("paired prediction audit", () => runConsoleRegression("800,800", require("./paired.cjs")));

test("professional workflow checkpoints review and resume", () => runConsoleRegression("800,800", require("./workflow-checkpoints.cjs")));

test("audit entity and time folds", () => runConsoleRegression("800,800", require("./split-audit.cjs")));

test("professional project model budget", () => runConsoleRegression("800,800", require("./model-budget.cjs")));

test("predeclared multiple testing", () => runConsoleRegression("800,800", require("./multiplicity.cjs")));

test("preview manuscript impact", () => runConsoleRegression("800,800", require("./impact.cjs")));

test("professional session fork", () => runConsoleRegression("800,800", require("./session-fork.cjs")));

test("professional preregistration locks the protocol before running", () =>
  runConsoleRegression("680,780", require("./preregistration.cjs")));
test("professional notebook runs individual cells in a persistent session", () =>
  runConsoleRegression("760,820", require("./notebook.cjs")));
test("professional experiment packages compare and rebuild isolated environments", () =>
  runConsoleRegression("760,820", require("./experiment-packages.cjs")));
test("professional subscriptions display research changes and affected claims", () =>
  runConsoleRegression("660,760", require("./subscriptions.cjs")));
test("professional project transfer previews imports and pins peer feedback", () =>
  runConsoleRegression("590,760", require("./transfer.cjs")));
test("professional joint search receipts follow the originating message", () =>
  runConsoleRegression("640,740", require("./joint.cjs")));
test("professional screening tracks cohorts, criteria and decisions", () =>
  runConsoleRegression("570,750", require("./screening.cjs")));
test("professional matrix traces evidence cells and exports selected fields", () =>
  runConsoleRegression("590,760", require("./matrix.cjs")));
test("professional PDF preserves multi-page table regions and refuses changed files", () =>
  runConsoleRegression("590,760", require("./pdf.cjs")));
test("professional tree handles study records and actions", () =>
  runConsoleRegression("680,780", require("./tree.cjs")));
test("professional quality handles study records and actions", () =>
  runConsoleRegression("680,780", require("./quality.cjs")));
test("professional passages checks scope and never loads text before selection", () =>
  runConsoleRegression("590,760", require("./passages.cjs")));
test("professional branches handles study records and actions", () =>
  runConsoleRegression("680,780", require("./branches.cjs")));
test("professional methods handles study records and actions", () =>
  runConsoleRegression("680,780", require("./methods.cjs")));
test("professional panel handles study records and actions", () =>
  runConsoleRegression("680,780", require("./panel.cjs")));
test("professional graph handles study records and actions", () =>
  runConsoleRegression("680,780", require("./graph.cjs")));
test("professional manuscript keeps numbered evidence and opens prior versions", () =>
  runConsoleRegression("620,730", require("./manuscript.cjs")));
test("a finished literature investigation delivers its document before offering continuation", () =>
  runConsoleRegression("680,720", require("./literature-summary.cjs")));

test("research sidebar tracks acceptance after all steps finish and resumes after clarification", () =>
  runConsoleRegression("1200,820", async function planAcceptance() {
    const get = id => document.getElementById(id);
    const wait = async (check, message) => {
      for (let i = 0; i < 120; i++) {
        if (check()) return;
        await new Promise(resolve => setTimeout(resolve, 20));
      }
      throw Error(message);
    };
    const project = {name:"Research",path:"C:\\Research\\Planning"};
    const tasks = [{id:"local", state:"needs_evidence"}, {id:"managed", state:"needs_clarification"}];
    const invoke = window.__TAURI__.core.invoke;
    const timeout = window.setTimeout;
    let polls = 0;
    let acceptAnswer;
    window.__TAURI__.core.invoke = async (command, args) => {
      if (command === "workspace_research_overview") {
        if (!args.includeArtifacts) polls++;
        return {tasks:tasks.map(task => ({...task, title:task.id, kind:"plan", total:3, finished:3,
          hosts:[], evidence_count:1})), artifacts:[], truncated:false};
      }
      if (command === "research_plan") {
        const {id, state} = tasks.find(task => task.id === args.taskId);
        return {task_id:id, topic:id, project:project.path, control:{state:"active", events:[], revision:0},
          decision:id === "local" ? null : {status:state === "succeeded" ? "completed" : state,
            model:{provider:"custom",model:"planner"}, approved:[1,2], revision:1, rounds:2, limit:4,
            question:state === "needs_clarification" ? {slot:"unit",question:"单位？"} : null},
          steps:["literature","metrics","join"].map((kind, i) => ({ordinal:i+1,kind,state:"succeeded",dependencies:[]})),
          provenance:[], comparisons:[], source_urls:[], report:"证据采集回执"};
      }
      if (command === "answer_research_question") {
        await new Promise(resolve => { acceptAnswer = resolve; });
        tasks[1].state = "thinking";
        return;
      }
      return invoke(command, args);
    };
    try {
      await projectDocument();
      window.KagentNavigation.openWorkspace(project);
      await window.KagentChat.selectSession(1, 1);
      window.setTimeout = (fn, ms, ...args) => timeout(fn, ms === 4000 ? 100 : ms, ...args);
      get("app-tools-toggle").click();
      get("tools-tab-research").click();
      const caption = () => document.querySelector(".research-task-state")?.textContent;
      await wait(() => caption()?.includes("待补证 · 3 / 3 步"), "finished steps must still show missing evidence");
      const select = get("research-task-select");
      select.value = "managed";
      select.dispatchEvent(new Event("change"));
      await wait(() => caption()?.includes("待用户澄清") && get("research-progress").textContent.includes("单位？"),
        "a pending decision must expose its question");
      await new Promise(resolve => timeout(resolve, 250));
      if (polls) throw Error("idle plans polled while waiting for user input");
      document.querySelector('[data-research-focus="task-detail:managed"]').click();
      await wait(() => !get("plan-answer-form").hidden, "open the pending decision");
      get("plan-answer").value = "百分数";
      get("plan-answer").dispatchEvent(new Event("input"));
      get("plan-answer-form").requestSubmit();
      const closed = new Promise(resolve => get("task-history").addEventListener("close", resolve, {once:true}));
      get("task-history-close").click();
      await closed;
      acceptAnswer();
      await wait(() => caption()?.includes("正在决策"), "resume overview after the answer even if the inspector closed");
      tasks[1].state = "succeeded";
      await wait(() => polls && caption()?.includes("已完成"), "poll until acceptance despite 3/3 steps");
      await fetch("/report", {method:"POST",body:"ok"});
    } catch (error) {
      await fetch("/report", {method:"POST",body:String(error.stack || error)});
    }
  }));

test("research sidebar shows completed steps even when their final events fall on a middle page", () =>
  runConsoleRegression("1200,820", async function replayAcrossThreePages() {
    const id = "five-step-job";
    const project = {name:"Replay",path:"C:\\Research\\Replay"};
    const events = [];
    const add = (step, state) => events.push({
      seq:events.length + 1, step, host:"node-a", operation:"op-" + step, workdir:"/project",
      state, exit_code:state === "已完成" ? 0 : null,
      source:events.length < 5 ? "作业登记" : "状态变更",
    });
    // Same order as workflow_events for a five-step job that succeeds on its first poll.
    for (let step = 1; step <= 5; step++) add(step, step === 1 ? "已排队" : "等待前置步骤");
    for (let step = 1; step <= 5; step++) {
      if (step > 1) add(step, "已排队");
      add(step, "正在启动");
      add(step, "已完成");
    }
    const pages = [];
    const invoke = window.__TAURI__.core.invoke;
    window.__TAURI__.core.invoke = async (command, args) => {
      if (command === "workspace_research_overview") {
        const task = {id, title:"Five steps", kind:"job", state:"succeeded", total:5,
          finished:5, hosts:["node-a"], evidence_count:0};
        return {tasks:[task], artifacts:[], truncated:false};
      }
      if (command === "task_replay") {
        pages.push(args.page);
        return {task_id:id, page:args.page, pages:3, total_events:19, phase:"已完成",
          steps:5, operations:5, accepted:5, expected:5,
          latest_operations:args.page === 1 ? events.filter(e => e.exit_code === 0) : undefined,
          events:events.slice(8 * (args.page - 1), 8 * args.page)};
      }
      return invoke(command, args);
    };
    try {
      await projectDocument();
      window.KagentNavigation.openWorkspace(project);
      await window.KagentChat.selectSession(1, 1);
      document.getElementById("app-tools-toggle").click();
      document.getElementById("tools-tab-research").click();
      let states = [];
      for (let i = 0; i < 120; i++) {
        await new Promise(resolve => setTimeout(resolve, 20));
        states = Array.from(document.querySelectorAll("#research-progress .research-step"), x => x.dataset.state);
        if (states.length === 5 && states.every(s => s === "succeeded")) break;
      }
      if (states.length !== 5 || states.some(s => s !== "succeeded")) {
        throw Error("Expected 5 completed steps. Read pages " + pages + ". Got " + states);
      }
      if (pages.some(page => page !== 1)) throw Error("Re-read event pages for the current state: " + pages);
      await fetch("/report", {method:"POST", body:"ok"});
    } catch (error) {
      await fetch("/report", {method:"POST", body:String(error.stack || error)});
    }
  }));
