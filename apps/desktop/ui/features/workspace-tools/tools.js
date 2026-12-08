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
  let tab = "files";
  let host = "";
  let overview = false;
  let preferredWidth = 360;
  let overviewWidth = 580;
  let drag;
  let project = history.state?.project?.path ?? null;

  const state = () => ({open:!pane.hidden, tab, host, overview});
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

  function publish(following) {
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
        publish();
      } else hostSelect.value = host;
    }
    updateHealth(nodes);
  }

  function open(nextTab = tab, {host:selectedHost, focus = true} = {}) {
    if (document.body.dataset.view !== "workspace" || !Object.hasOwn(tabs, nextTab)) return;
    const following = log.scrollHeight - log.clientHeight - log.scrollTop < 4;
    beforeChange();
    syncHosts();
    if (selectedHost !== undefined && Array.from(hostSelect.options).some(option => option.value === selectedHost)) {
      host = selectedHost;
      overview = false;
    }
    tab = nextTab;
    pane.hidden = false;
    publish(following);
    if (focus) tabs[tab].focus({preventScroll:true});
  }

  function close({restoreFocus = true} = {}) {
    if (pane.hidden) return;
    const following = log.scrollHeight - log.clientHeight - log.scrollTop < 4;
    beforeChange();
    pane.hidden = true;
    publish(following);
    if (restoreFocus) toggle.focus({preventScroll:true});
  }

  function togglePane(nextTab) {
    if (!pane.hidden && (nextTab === undefined || nextTab === tab)) close();
    else open(nextTab);
  }

  function selectHost(next) {
    if (!Array.from(hostSelect.options).some(option => option.value === next)) return;
    if (next === host && !overview) return;
    beforeChange();
    host = next;
    overview = false;
    publish();
  }

  function setOverview(open) {
    if (overview === open) return;
    beforeChange();
    overview = open;
    publish();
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
  document.addEventListener("kagent:workspace-left", () => close({restoreFocus:false}));
  document.addEventListener("kagent:project-opened", event => {
    const next = event.detail?.path ?? null;
    if (project === next) return;
    project = next;
    host = "";
    overview = false;
    close({restoreFocus:false});
    hostSelect.value = host;
  });
  document.addEventListener("kagent:navigation-updated", () => { toggle.hidden = document.body.dataset.view !== "workspace"; });
  window.addEventListener("resize", () => { if (!pane.hidden) layout(); });
  window.addEventListener("kagent:localechange", () => updateHealth());
  new ResizeObserver(() => { if (!pane.hidden) layout(); }).observe(sidebar);
  syncHosts();
})();
