"use strict";

(() => {
  const get = id => document.getElementById(id);
  const bar = get("app-command-bar");
  const status = get("app-command-status");
  const frame = get("project-page");
  const sidebar = get("app-sidebar-toggle");
  const back = get("app-go-back");
  const forward = get("app-go-forward");
  const help = get("app-help-dialog");
  const tools = window.KagentWorkspaceTools;
  const navigation = window.KagentNavigation;
  const triggers = [...bar.querySelectorAll(".app-menu-trigger")];
  const byAction = new Map([...bar.querySelectorAll("[data-menu-action]")].map(item => [item.dataset.menuAction, item]));
  const panelFor = trigger => get(trigger.getAttribute("aria-controls"));
  const choices = trigger => [...panelFor(trigger).querySelectorAll("button:enabled")];
  let triggerOpen;
  let editContext;
  let statusTimer;
  let choosingFolder = false;
  let collapsed = false;
  try { collapsed = localStorage.getItem("kagent.sidebar-collapsed") === "true"; }
  catch { /* A new window can use its default sidebar. */ }

  function showStatus(zh, en) {
    clearTimeout(statusTimer);
    status.dataset.en = en;
    status.textContent = zh;
    statusTimer = setTimeout(() => {
      status.textContent = "";
      delete status.dataset.en;
    }, 6500);
  }

  const nativeWindow = window.__TAURI__?.window?.getCurrentWindow();
  if (nativeWindow) {
    const maximize = get("app-window-maximize");
    const reportWindowError = () => showStatus("无法执行窗口操作。", "Could not perform the window action.");
    let resizeTimer;
    async function syncMaximized() {
      const maximized = await nativeWindow.isMaximized();
      if (maximize.dataset.maximized === String(maximized)) return;
      maximize.dataset.maximized = String(maximized);
      const zh = maximized ? "还原窗口" : "最大化";
      const en = maximized ? "Restore Window" : "Maximize";
      maximize.dataset.enTitle = maximize.dataset.enAriaLabel = en;
      maximize.title = zh;
      maximize.setAttribute("aria-label", zh);
    }
    get("app-window-minimize").addEventListener("click", () => nativeWindow.minimize().catch(reportWindowError));
    get("app-window-close").addEventListener("click", () => nativeWindow.close().catch(reportWindowError));
    maximize.addEventListener("click", () => nativeWindow.toggleMaximize().then(syncMaximized).catch(reportWindowError));
    window.addEventListener("resize", () => {
      clearTimeout(resizeTimer);
      resizeTimer = setTimeout(() => syncMaximized().catch(reportWindowError), 80);
    });
    get("app-window-controls").hidden = false;
    syncMaximized().catch(reportWindowError);
  }

  function captureEditContext() {
    const surface = frame.hidden ? document : frame.contentDocument;
    const active = surface?.activeElement;
    if (!active || bar.contains(active)) return;
    const editor = active.matches("textarea, input:not([type]), input:is([type=text], [type=search], [type=url], [type=tel], [type=email], [type=password], [type=number])") || active.isContentEditable
      ? active : null;
    const selection = surface.getSelection();
    const range = selection?.rangeCount && !selection.isCollapsed ? selection.getRangeAt(0).cloneRange() : null;
    editContext = {surface, editor, range};
  }

  function editorFor(context) {
    const editor = context?.editor;
    return editor?.isConnected && editor.getClientRects().length && !editor.matches(":disabled") ? editor : null;
  }

  function rangeFor(context) {
    const range = context?.range;
    return range?.startContainer.isConnected && range.getClientRects().length ? range : null;
  }

  function selectionText(context) {
    const editor = editorFor(context);
    if (editor?.type === "password") return "";
    if (editor && Number.isInteger(editor.selectionStart)) return editor.value.slice(editor.selectionStart, editor.selectionEnd);
    return rangeFor(context)?.toString() || "";
  }

  function syncToolsMenu() {
    const {open, tab} = tools.state();
    byAction.get("toggle-tools").setAttribute("aria-checked", String(open));
    for (const name of ["files", "terminals", "research"]) {
      byAction.get(`toggle-${name}`).setAttribute("aria-checked", String(open && name === tab));
    }
  }

  function refreshControls() {
    const inWorkspace = document.body.dataset.view === "workspace";
    document.body.dataset.sidebar = collapsed ? "collapsed" : "expanded";
    sidebar.disabled = !inWorkspace;
    sidebar.setAttribute("aria-pressed", String(inWorkspace && !collapsed));
    back.disabled = !navigation.canGoBack();
    forward.disabled = !navigation.canGoForward();
    byAction.get("open-folder").disabled = choosingFolder;
    for (const name of ["project-home", "toggle-sidebar", "toggle-tools", "toggle-files", "toggle-terminals", "toggle-research", "task-history"]) byAction.get(name).disabled = !inWorkspace;
    byAction.get("toggle-sidebar").setAttribute("aria-checked", String(inWorkspace && !collapsed));
    syncToolsMenu();
    const editor = editorFor(editContext);
    const canEdit = Boolean(editor && !editor.readOnly);
    for (const name of ["undo", "redo", "paste"]) byAction.get(name).disabled = !canEdit;
    byAction.get("select-all").disabled = !editor;
    const hasSelection = Boolean(selectionText(editContext));
    byAction.get("cut").disabled = !(canEdit && hasSelection);
    byAction.get("copy").disabled = !hasSelection;
  }

  function focusTrigger(trigger) {
    for (const item of triggers) item.tabIndex = item === trigger ? 0 : -1;
    trigger.focus({preventScroll:true});
  }

  function closeMenu(returnFocus = false) {
    if (!triggerOpen) return;
    const trigger = triggerOpen;
    triggerOpen = null;
    trigger.setAttribute("aria-expanded", "false");
    panelFor(trigger).hidden = true;
    if (returnFocus) focusTrigger(trigger);
  }

  function openMenu(trigger, last = false) {
    if (triggerOpen !== trigger) {
      if (!triggerOpen) captureEditContext();
      closeMenu();
      triggerOpen = trigger;
      trigger.setAttribute("aria-expanded", "true");
      panelFor(trigger).hidden = false;
    }
    refreshControls();
    focusTrigger(trigger);
    const available = choices(trigger);
    (last ? available.at(-1) : available[0])?.focus({preventScroll:true});
  }

  function toggleSidebar() {
    const log = get("chat-log");
    const following = log.scrollTop + log.clientHeight >= log.scrollHeight - 3;
    collapsed = !collapsed;
    try { localStorage.setItem("kagent.sidebar-collapsed", String(collapsed)); }
    catch { /* The current window still reflects the change. */ }
    refreshControls();
    if (following) log.scrollTop = log.scrollHeight;
  }

  function homeAction(id) {
    if (frame.hidden) navigation.openHome();
    const invoke = () => { if (!frame.hidden) frame.contentDocument?.getElementById(id)?.click(); };
    const page = frame.contentDocument;
    if (page?.readyState === "complete" && page.getElementById(id)) invoke();
    else frame.addEventListener("load", invoke, {once:true});
  }

  async function openFolder() {
    if (!frame.hidden) return homeAction("project-open");
    const source = history.state;
    const stillInWorkspace = () => frame.hidden && history.state?.workspaceStep === source?.workspaceStep &&
      history.state?.project?.path === source?.project?.path;
    choosingFolder = true;
    refreshControls();
    try {
      const folder = await navigation.invoke("select_project_folder", {
        initialDirectory:source?.project?.path,
        language:window.KagentLocale?.language,
      });
      if (!folder || !stillInWorkspace()) return;
      const project = await navigation.invoke("project_open", {path:folder});
      if (stillInWorkspace()) navigation.openWorkspace(project);
    } catch (error) {
      if (stillInWorkspace()) showStatus(`无法打开文件夹 · ${error}`, `Could not open the folder · ${error}`);
    } finally {
      choosingFolder = false;
      refreshControls();
    }
  }

  async function edit(command) {
    const context = editContext;
    const surface = context?.surface;
    if (!surface) return;
    const editor = editorFor(context);
    const range = rangeFor(context);
    editor?.focus({preventScroll:true});
    if (range && (!editor || editor.isContentEditable)) {
      const selection = surface.getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
    }
    const clipboard = surface.defaultView.navigator.clipboard;
    if (command === "paste") {
      try {
        const text = await clipboard.readText();
        if (editor?.isConnected && surface.activeElement === editor && !editor.readOnly && text) {
          surface.execCommand("insertText", false, text);
        }
      } catch {
        showStatus("剪贴板读取失败，可在输入框中按 Ctrl+V。", "Could not read the clipboard. Press Ctrl+V in the editor.");
      }
      return;
    }
    if (surface.execCommand(command) || !["copy", "cut"].includes(command)) return;
    const selected = selectionText(context);
    try {
      if (!selected) return;
      await clipboard.writeText(selected);
      if (command === "cut" && editor?.isConnected && surface.activeElement === editor && !editor.readOnly && selectionText(context) === selected) {
        surface.execCommand("delete");
      }
    } catch {
      showStatus("无法访问系统剪贴板。", "The system clipboard is unavailable.");
    }
  }

  const actions = {
    "new-project": () => homeAction("project-new"),
    "open-folder": openFolder,
    "project-home": () => navigation.openHome(),
    settings: () => window.KagentSettings.open(),
    undo: () => edit("undo"),
    redo: () => edit("redo"),
    cut: () => edit("cut"),
    copy: () => edit("copy"),
    paste: () => edit("paste"),
    "select-all": () => edit("selectAll"),
    "toggle-sidebar": toggleSidebar,
    "toggle-tools": () => tools.toggle(),
    "toggle-files": () => tools.toggle("files"),
    "toggle-terminals": () => tools.toggle("terminals"),
    "toggle-research": () => tools.toggle("research"),
    "task-history": () => get("open-task-history").click(),
    guide: () => help.showModal(),
    updates: () => window.KagentSettings.open("updates"),
  };

  bar.addEventListener("click", event => {
    const button = event.target.closest("button");
    if (!button || button.disabled) return;
    if (triggers.includes(button)) {
      if (triggerOpen === button) closeMenu(true);
      else openMenu(button);
    } else if (button.dataset.menuAction) {
      closeMenu(true);
      actions[button.dataset.menuAction]();
    } else {
      closeMenu();
      if (button === sidebar) toggleSidebar();
      if (button === back) navigation.back();
      if (button === forward) navigation.forward();
    }
  });

  bar.addEventListener("keydown", event => {
    const trigger = triggerOpen || event.target.closest(".app-menu-trigger");
    if (!trigger) return;
    const {key} = event;
    if (key === "Tab") return closeMenu(true);
    if (key === "Escape" && triggerOpen) closeMenu(true);
    else if (key === "ArrowLeft" || key === "ArrowRight") {
      const offset = key === "ArrowLeft" ? -1 : 1;
      const next = triggers[(triggers.indexOf(trigger) + offset + triggers.length) % triggers.length];
      if (triggerOpen) openMenu(next);
      else focusTrigger(next);
    } else if (key === "ArrowDown" || key === "ArrowUp") {
      if (!triggerOpen) openMenu(trigger, key === "ArrowUp");
      else {
        const items = choices(trigger);
        const current = items.indexOf(document.activeElement);
        const next = current < 0 ? (key === "ArrowDown" ? 0 : items.length - 1)
          : (current + (key === "ArrowDown" ? 1 : -1) + items.length) % items.length;
        items[next]?.focus({preventScroll:true});
      }
    } else if (key === "Home" || key === "End") {
      const items = triggerOpen ? choices(trigger) : triggers;
      const next = key === "Home" ? items[0] : items.at(-1);
      if (triggerOpen) next?.focus({preventScroll:true});
      else focusTrigger(next);
    } else return;
    event.preventDefault();
  });

  function dismissOnOutsideClick(event) {
    if (bar.contains(event.target)) captureEditContext();
    else closeMenu();
  }

  function captureFocus(event) {
    if (!bar.contains(event.target) && event.target !== frame) {
      closeMenu();
      captureEditContext();
    }
  }

  function handleShortcut(event) {
    if (event.defaultPrevented || event.isComposing || event.repeat || document.querySelector("dialog:modal")) return;
    if (event.key === "F10" && !event.shiftKey) {
      captureEditContext();
      if (triggerOpen) closeMenu(true);
      else focusTrigger(triggers[0]);
      event.preventDefault();
      return;
    }
    if (!frame.hidden && frame.contentDocument?.querySelector("dialog:modal")) return;
    if (event.altKey && !event.ctrlKey && !event.shiftKey && event.key === "ArrowLeft") navigation.back();
    else if (event.altKey && !event.ctrlKey && !event.shiftKey && event.key === "ArrowRight") navigation.forward();
    else if (event.ctrlKey && event.key === ",") window.KagentSettings.open();
    else return;
    event.preventDefault();
  }

  function watchSurface(surface) {
    surface.addEventListener("focusin", captureFocus);
    surface.addEventListener("pointerdown", dismissOnOutsideClick);
    surface.addEventListener("keydown", handleShortcut);
  }

  watchSurface(document);
  frame.addEventListener("load", () => {
    if (frame.contentDocument) watchSurface(frame.contentDocument);
  });
  document.addEventListener("kagent:navigation-updated", () => {
    closeMenu();
    captureEditContext();
    refreshControls();
  });
  document.addEventListener("kagent:tools-updated", syncToolsMenu);
  help.addEventListener("close", () => {
    if (!triggerOpen && !document.querySelector("dialog[open]")) focusTrigger(get("app-menu-help"));
  });
  refreshControls();
})();
