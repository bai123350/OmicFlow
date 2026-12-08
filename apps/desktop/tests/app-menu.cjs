module.exports = async function checkAppMenu() {
  const get = id => document.getElementById(id);
  const menu = id => get(`app-menu-${id}`);
  const action = id => document.querySelector(`[data-menu-action="${id}"]`);
  const assert = (value, message) => { if (!value) throw Error(message); };
  const tick = () => new Promise(resolve => setTimeout(resolve, 15));
  async function until(check, label) {
    const end = Date.now() + 3000;
    while (Date.now() < end) {
      if (check()) return;
      await tick();
    }
    throw Error(label);
  }
  function use(group, command) {
    menu(group).click();
    assert(!action(command).disabled && !action(command).parentElement.hidden, `usable ${command}`);
    action(command).click();
  }
  try {
    const frame = get("project-page");
    const bar = get("app-command-bar");
    assert(bar && get("app-sidebar-toggle").disabled, "the Home command bar has no active workspace sidebar");
    const caption = get("app-window-controls");
    const maximize = get("app-window-maximize");
    const dragRegion = bar.querySelector(".app-titlebar-space[data-tauri-drag-region]");
    assert(caption && bar.contains(caption) && !caption.hidden && !bar.textContent.includes("OmicFlow") &&
      dragRegion, "one titlebar contains the app menu, drag region and native controls without a caption");
    for (const control of [dragRegion, maximize, get("app-window-close")]) {
      const rect = control.getBoundingClientRect();
      assert(rect.width > 0 && control.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2)),
        "the drag region and window buttons have unobstructed hit targets");
    }
    get("app-window-minimize").click();
    maximize.click();
    await until(() => maximize.title === "还原窗口", "maximizing exposes a restore control");
    maximize.click();
    await until(() => maximize.title === "最大化", "restoring exposes a maximize control");
    get("app-window-close").click();
    assert(window.windowActions.join(",") === "minimize,toggleMaximize,toggleMaximize,close", "each control invokes its native window action");
    assert(get("app-go-back").disabled && get("app-go-forward").disabled, "first opening has no back or forward route");
    await until(() => frame.contentDocument?.getElementById("project-new"), "Home controls loaded");
    const home = frame.contentDocument;
    assert(Math.abs(frame.getBoundingClientRect().top - bar.getBoundingClientRect().bottom) < 1,
      "the Home iframe starts below the menu");
    use("file", "new-project");
    await until(() => home.getElementById("project-dialog").open, "New Project opens the actual project form even during startup");
    home.getElementById("project-cancel").click();
    window.chosenFolder = "C:\\Research\\Menu";
    use("file", "open-folder");
    await until(() => document.body.dataset.view === "workspace", "Open Folder opens the real project workspace");
    assert(history.state.project.path === window.chosenFolder, "the opened project comes from the folder picker");
    assert(!get("app-go-back").disabled && get("app-go-forward").disabled, "the workspace entry enables Back");
    const composer = get("chat-question");
    composer.focus();
    document.execCommand("insertText", false, "menu draft");
    window.chosenFolder = null;
    const previousStep = history.state.workspaceStep;
    const previousPath = history.state.project.path;
    use("file", "open-folder");
    await until(() => !action("open-folder").disabled, "the cancelled picker finishes");
    assert(document.body.dataset.view === "workspace" && history.state.workspaceStep === previousStep &&
      history.state.project.path === previousPath && composer.value === "menu draft",
      "cancelling Open Folder in a workspace preserves the project, history and draft");
    use("edit", "undo");
    assert(composer.value === "", "Undo acts on the previously focused composer");
    use("edit", "redo");
    assert(composer.value === "menu draft", "Redo restores the edit");
    use("edit", "select-all");
    assert(composer.selectionStart === 0 && composer.selectionEnd === composer.value.length,
      "Select All selects the text in the composer");
    let copied = "";
    const nativeEdit = document.execCommand.bind(document);
    document.execCommand = (command, ...args) => ["cut", "copy"].includes(command) ? false : nativeEdit(command, ...args);
    Object.defineProperty(navigator, "clipboard", {configurable:true, value:{
      writeText: async value => { copied = value; }, readText: async () => copied,
    }});
    use("edit", "copy");
    await until(() => copied === "menu draft", "Copy sends the selection to the clipboard API");
    use("edit", "cut");
    await until(() => composer.value === "", "Cut writes and removes the selection");
    use("edit", "paste");
    await until(() => composer.value === "menu draft", "Paste inserts clipboard text as a normal editor action");
    const secret = document.createElement("input");
    secret.type = "password";
    secret.value = "fixture credential";
    get("chat-form").before(secret);
    secret.focus();
    secret.select();
    menu("edit").click();
    assert(action("cut").disabled && action("copy").disabled && !action("paste").disabled,
      "the edit menu accepts paste in password fields without copying out credentials");
    menu("edit").click();
    secret.remove();
    use("view", "toggle-sidebar");
    assert(!get("workspace-sidebar").getClientRects().length, "View hides the sidebar");
    get("app-sidebar-toggle").click();
    assert(get("workspace-sidebar").getClientRects().length > 0, "the toolbar sidebar button restores it");
    use("view", "toggle-terminals");
    const tools = get("workspace-tools");
    assert(!tools.hidden && !get("fleet-workspace").hidden && get("files-pane").hidden &&
      action("toggle-terminals").getAttribute("aria-checked") === "true", "View opens Terminals inside the shared tools dock");
    use("view", "toggle-files");
    assert(!tools.hidden && !get("files-pane").hidden && get("fleet-workspace").hidden &&
      action("toggle-files").getAttribute("aria-checked") === "true" && action("toggle-terminals").getAttribute("aria-checked") === "false",
      "View switches the open dock to Files and reports the active tab");
    use("view", "toggle-tools");
    assert(tools.hidden && action("toggle-tools").getAttribute("aria-checked") === "false", "View closes the shared tools dock");
    use("view", "toggle-tools");
    assert(!tools.hidden && !get("files-pane").hidden, "View reopens the last tools tab");
    use("view", "toggle-terminals");
    use("view", "toggle-terminals");
    assert(tools.hidden, "selecting the active Terminals tab again closes the dock");
    use("view", "task-history");
    assert(get("task-history").open && get("task-history").getBoundingClientRect().top >= bar.getBoundingClientRect().bottom,
      "View opens the real task history with its header below the command bar");
    get("task-history-close").click();
    use("help", "guide");
    assert(get("app-help-dialog").open, "Help opens the local usage guide");
    get("app-help-close").click();
    menu("file").click();
    await tick();
    assert(document.activeElement === action("new-project"), "closing Help does not steal focus from a newly opened menu");
    menu("file").dispatchEvent(new KeyboardEvent("keydown", {key:"Escape", bubbles:true}));
    use("help", "updates");
    assert(get("workspace-settings").open && !document.querySelector('[data-settings-section="updates"]').hidden,
      "Help routes to the real updates page");
    get("settings-back").click();
    use("file", "settings");
    assert(get("workspace-settings").open, "File opens settings");
    const language = get("settings-language");
    if (language) {
      language.value = "en";
      language.dispatchEvent(new Event("change"));
      assert(menu("file").textContent === "File" && menu("help").textContent === "Help" &&
        action("open-folder").textContent === "Open Folder…" && get("app-help-title").textContent === "OmicFlow User Guide" &&
        maximize.title === "Maximize" && get("app-window-close").title === "Close Window",
        "switching to English translates the toolbar, window controls, menu actions and Help guide");
      language.value = "zh-CN";
      language.dispatchEvent(new Event("change"));
      assert(menu("file").textContent === "文件" && get("app-help-title").textContent === "OmicFlow 使用指南",
        "switching back to Chinese restores the menu and Help guide");
    }
    get("settings-search").focus();
    get("workspace-settings").close();
    menu("edit").click();
    assert(action("paste").disabled && action("undo").disabled && action("select-all").disabled,
      "Edit ignores a search field whose settings dialog was closed");
    menu("edit").dispatchEvent(new KeyboardEvent("keydown", {key:"Escape", bubbles:true}));
    menu("file").focus();
    menu("file").dispatchEvent(new KeyboardEvent("keydown", {key:"ArrowDown", bubbles:true}));
    assert(document.activeElement === action("new-project"), "Arrow Down opens the menu and focuses its first action");
    document.activeElement.dispatchEvent(new KeyboardEvent("keydown", {key:"Escape", bubbles:true}));
    assert(action("new-project").parentElement.hidden && document.activeElement === menu("file"), "Escape closes the menu and returns focus");
    get("app-go-back").click();
    await until(() => document.body.dataset.view === "home", "Back returns to the project home");
    assert(get("app-go-back").disabled && !get("app-go-forward").disabled, "Back updates history boundaries");
    get("app-go-forward").click();
    await until(() => document.body.dataset.view === "workspace", "Forward returns to the workspace");
    assert(composer.value === "menu draft", "navigation preserves the conversation draft");
    use("view", "toggle-files");
    use("file", "project-home");
    assert(document.body.dataset.view === "home" && tools.hidden && get("app-tools-toggle").hidden && action("toggle-tools").disabled,
      "project home closes the workspace tools and removes their controls from use");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) { await fetch("/report", {method:"POST", body:String(error.stack || error)}); }
};
