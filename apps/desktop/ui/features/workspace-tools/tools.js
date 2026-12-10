"use strict";

(() => {
  const get = id => document.getElementById(id);
  const pane = get("workspace-tools");
  const toggle = get("app-tools-toggle");
  const hostSelect = get("tools-host");
  const health = get("tools-host-health");
  const location = get("tools-location");
  const sidebar = get("workspace-sidebar");
  const chat = get("chat-dock");
  const log = get("chat-log");
  const resizeHandle = get("tools-resize");
  const tabs = {files:get("tools-tab-files"), terminals:get("tools-tab-terminals"), research:get("tools-tab-research")};
  const panels = {files:get("files-pane"), terminals:get("fleet-workspace"), research:get("research-pane")};
  const tabOrder = Object.keys(tabs);
  const fleet = window.KagentFleet;
  const locale = window.KagentLocale;
  const compact = matchMedia("(max-width: 999px)");
  const minWidth = 300;
  const minChatWidth = 460;
  const storagePrefix = "kagent.workspace-tools.view.v1:";
  const unsavedViews = new Map();
  const savedViews = new Map();
  let tab = "files";
  let host = "";
  let overview = false;
  let preferredWidth = 360;
  let overviewWidth = 580;
  let drag;
  let projectPath = history.state?.project?.path ?? null;
  let sessionId = null;
  let inWorkspace = false;
  let pendingHostView;

  const currentView = () => ({open:!pane.hidden, tab, host, overview});
  const state = () => ({...currentView(), projectPath, sessionId});
  const viewKey = () => JSON.stringify([projectPath, sessionId]);
  const knownHost = alias => Array.from(hostSelect.options).some(option => option.value === alias);
  const isOverview = () => tab === "terminals" && overview;
  const maxWidth = () => Math.max(minWidth, Math.floor(document.body.clientWidth - sidebar.offsetWidth - minChatWidth));
  const clampWidth = value => Math.min(maxWidth(), Math.max(minWidth, Math.round(value)));

  function layout(following = !chat.inert && log.scrollHeight - log.clientHeight - log.scrollTop < 4) {
    const full = !pane.hidden && compact.matches;
    const docked = !pane.hidden && !full;
    if (pane.hidden) delete document.body.dataset.toolsMode;
    else document.body.dataset.toolsMode = full ? "full" : "docked";
    resizeHandle.hidden = !docked;
    chat.inert = sidebar.inert = full;
    if (docked) {
      const width = clampWidth(isOverview() ? overviewWidth : preferredWidth);
      document.body.style.setProperty("--tools-width", `${width}px`);
      resizeHandle.setAttribute("aria-valuenow", String(width));
      resizeHandle.setAttribute("aria-valuemin", String(minWidth));
      resizeHandle.setAttribute("aria-valuemax", String(maxWidth()));
    }
    if (!full && following) log.scrollTop = log.scrollHeight;
  }

  function rememberView(view) {
    if (sessionId === null) {
      unsavedViews.set(projectPath, view);
      return;
    }
    const key = viewKey();
    savedViews.set(key, view);
    try { localStorage.setItem(storagePrefix + key, JSON.stringify(view)); }
    catch { /* The view can still be restored while the window is running. */ }
  }

  function recalledView() {
    if (sessionId === null) return unsavedViews.get(projectPath);
    const key = viewKey();
    if (savedViews.has(key)) return savedViews.get(key);
    try { return JSON.parse(localStorage.getItem(storagePrefix + key) ?? "null"); }
    catch { return null; }
  }

  function publish(following, {remember = false} = {}) {
    toggle.setAttribute("aria-expanded", String(!pane.hidden));
    for (const [name, button] of Object.entries(tabs)) {
      button.setAttribute("aria-selected", String(name === tab));
      button.tabIndex = name === tab ? 0 : -1;
      panels[name].hidden = pane.hidden || name !== tab;
    }
    location.hidden = tab === "research";
    hostSelect.value = host;
    layout(following);
    updateHealth();
    if (remember && inWorkspace) {
      pendingHostView = undefined;
      rememberView(currentView());
    }
    document.dispatchEvent(new CustomEvent("kagent:tools-updated", {detail:state()}));
  }

  function updateHealth(nodes = fleet.nodes()) {
    const node = nodes.find(item => host ? item.host === host : item.local);
    const label = locale.text(node?.status || "待采样");
    health.dataset.health = node?.health || "pending";
    if (health.title !== label) {
      health.title = label;
      health.setAttribute("aria-label", label);
    }
  }

  function beforeChange() {
    if (!pane.hidden && tab === "terminals") document.dispatchEvent(new Event("kagent:tools-changing"));
  }

  function syncHosts() {
    const nodes = fleet.nodes();
    const aliases = nodes.filter(node => !node.local).map(node => node.host);
    const options = Array.from(hostSelect.options).slice(1);
    if (options.length !== aliases.length || options.some((option, i) => option.value !== aliases[i])) {
      hostSelect.replaceChildren(hostSelect.options[0], ...aliases.map(alias => {
        const option = new Option(alias, alias);
        option.translate = false;
        return option;
      }));
      if (host && !aliases.includes(host)) {
        beforeChange();
        host = "";
        publish(undefined, {remember:true});
      } else hostSelect.value = host;
    }
    updateHealth(nodes);
  }

  function open(nextTab = tab, {host:selectedHost, focus = true} = {}) {
    if (document.body.dataset.view !== "workspace" || !Object.hasOwn(tabs, nextTab)) return;
    if (pendingHostView && selectedHost === undefined) {
      pendingHostView = {...pendingHostView, open:true, tab:nextTab};
      rememberView(pendingHostView);
      return;
    }
    const following = log.scrollHeight - log.clientHeight - log.scrollTop < 4;
    beforeChange();
    syncHosts();
    if (selectedHost !== undefined && knownHost(selectedHost)) {
      host = selectedHost;
      overview = false;
    }
    tab = nextTab;
    pane.hidden = false;
    publish(following, {remember:true});
    if (focus) tabs[tab].focus({preventScroll:true});
  }

  function close({restoreFocus = true} = {}) {
    if (pane.hidden) return;
    const following = log.scrollHeight - log.clientHeight - log.scrollTop < 4;
    beforeChange();
    pane.hidden = true;
    publish(following, {remember:true});
    if (restoreFocus) toggle.focus({preventScroll:true});
  }

  function togglePane(nextTab) {
    if (!pane.hidden && (nextTab === undefined || nextTab === tab)) close();
    else open(nextTab);
  }

  function selectHost(next) {
    if (!knownHost(next)) return;
    if (next === host && !overview) return;
    beforeChange();
    host = next;
    overview = false;
    publish(undefined, {remember:true});
  }

  function setOverview(open) {
    if (overview === open) return;
    beforeChange();
    overview = open;
    publish(undefined, {remember:true});
  }

  function restoreScope(nextSession = sessionId) {
    const nextProject = history.state?.project?.path ?? null;
    const visible = document.body.dataset.view === "workspace";
    if (sessionId === nextSession && projectPath === nextProject && inWorkspace === visible) return;
    const heldFocus = pane.contains(document.activeElement);
    const following = log.scrollHeight - log.clientHeight - log.scrollTop < 4;
    const initialView = sessionId === null && nextSession !== null && projectPath === nextProject
      ? unsavedViews.get(projectPath) : null;
    if (initialView) unsavedViews.delete(projectPath);
    beforeChange();
    projectPath = nextProject;
    sessionId = nextSession;
    inWorkspace = visible;
    const view = initialView ?? recalledView();
    pendingHostView = !fleet.hostsLoaded && (view?.host || view?.overview) ? view : undefined;
    tab = Object.hasOwn(tabs, view?.tab) ? view.tab : "files";
    host = knownHost(view?.host) ? view.host : "";
    overview = view?.overview === true && hostSelect.options.length > 1;
    pane.hidden = !visible || view?.open !== true || Boolean(pendingHostView);
    if (initialView) rememberView(pendingHostView ?? {...currentView(), open:initialView.open});
    publish(following);
    if (!pane.hidden && (compact.matches || heldFocus)) tabs[tab].focus({preventScroll:true});
    else if (visible && heldFocus) toggle.focus({preventScroll:true});
  }

  function setWidth(next) {
    if (isOverview()) overviewWidth = clampWidth(next);
    else preferredWidth = clampWidth(next);
    layout();
  }

  window.KagentWorkspaceTools = {open, close, toggle:togglePane, selectHost, setOverview, state, get compact() { return compact.matches; }};
  toggle.addEventListener("click", () => togglePane());
  get("tools-close").addEventListener("click", () => close());
  hostSelect.addEventListener("change", () => selectHost(hostSelect.value));
  for (const [name, button] of Object.entries(tabs)) button.addEventListener("click", () => open(name));
  pane.querySelector('[role="tablist"]').addEventListener("keydown", event => {
    if (!Object.values(tabs).includes(event.target)) return;
    const index = tabOrder.indexOf(tab);
    const next = {
      ArrowLeft:tabOrder[(index + tabOrder.length - 1) % tabOrder.length],
      ArrowRight:tabOrder[(index + 1) % tabOrder.length],
      Home:tabOrder[0], End:tabOrder.at(-1),
    }[event.key];
    if (typeof next !== "string") return;
    event.preventDefault();
    open(next);
  });

  resizeHandle.addEventListener("pointerdown", event => {
    if (event.button !== 0) return;
    event.preventDefault();
    resizeHandle.focus({preventScroll:true});
    resizeHandle.setPointerCapture(event.pointerId);
    drag = {id:event.pointerId, x:event.clientX, width:pane.getBoundingClientRect().width};
    resizeHandle.dataset.dragging = "";
  });
  resizeHandle.addEventListener("pointermove", event => {
    if (drag?.id === event.pointerId) setWidth(drag.width + drag.x - event.clientX);
  });
  resizeHandle.addEventListener("lostpointercapture", () => {
    drag = null;
    delete resizeHandle.dataset.dragging;
  });
  resizeHandle.addEventListener("keydown", event => {
    const width = pane.getBoundingClientRect().width;
    const next = {ArrowLeft:width + 16, ArrowRight:width - 16, Home:minWidth, End:maxWidth()}[event.key];
    if (!Number.isFinite(next)) return;
    event.preventDefault();
    setWidth(next);
  });

  document.addEventListener("keydown", event => {
    if (event.key !== "Escape" || event.defaultPrevented || pane.hidden || document.querySelector("dialog[open]")) return;
    if (!compact.matches && !pane.contains(event.target) && event.target !== toggle) return;
    event.preventDefault();
    close();
  });
  document.addEventListener("kagent:fleet-updated", syncHosts);
  document.addEventListener("kagent:fleet-loaded", () => {
    if (!pendingHostView) return;
    const view = pendingHostView;
    pendingHostView = undefined;
    const missingHost = view.host && !knownHost(view.host);
    host = missingHost ? "" : view.host || "";
    tab = Object.hasOwn(tabs, view.tab) ? view.tab : "files";
    overview = view.overview === true && hostSelect.options.length > 1;
    pane.hidden = !inWorkspace || view.open !== true || Boolean(missingHost);
    publish();
    if (!pane.hidden && compact.matches) tabs[tab].focus({preventScroll:true});
  });
  document.addEventListener("kagent:chat-session-changed", event => {
    const id = event.detail.sessionId;
    restoreScope(Number.isSafeInteger(id) && id > 0 ? id : null);
  });
  document.addEventListener("kagent:navigation-updated", () => {
    toggle.hidden = document.body.dataset.view !== "workspace";
    restoreScope();
  });
  window.addEventListener("resize", () => { if (!pane.hidden) layout(); });
  window.addEventListener("kagent:localechange", () => updateHealth());
  new ResizeObserver(() => { if (!pane.hidden) layout(); }).observe(sidebar);
  syncHosts();
})();
