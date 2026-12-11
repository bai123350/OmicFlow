module.exports = async function checkFilesPane() {
  const get = id => document.getElementById(id);
  const check = (condition, message) => { if (!condition) throw Error(message); };
  const waitFor = async (condition, message) => {
    for (let attempt = 0; attempt < 120; attempt++) {
      if (condition()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(message);
  };
  const project = "C:\\Research\\Files";
  const notes = "C:\\Research\\Files\\notes";
  const pickerFolder = "C:\\Research\\Archive";
  const remoteHost = "cluster-fixture";
  const remoteHome = "/home/analyst";
  const remoteFolder = "/srv/analyses";
  const remoteFile = "/srv/analyses/结果.txt";
  const previewText = "<strong>原文</strong>\n登记编号：1234";
  const directory = (name, path) => ({name, path, kind:"directory", size:null, modified:1700000000000});
  const file = (name, path) => ({name, path, kind:"file", size:24, modified:1700000000000});
  const listings = new Map([
    [project, {parent:"C:\\Research", entries:[directory("notes", notes), file("README.md", project + "\\README.md")]}],
    [notes, {parent:project, entries:[directory("data", notes + "\\data"), file("笔记.txt", notes + "\\笔记.txt")]}],
    [notes + "\\data", {parent:notes, entries:[file("counts.csv", notes + "\\data\\counts.csv")]}],
    [pickerFolder, {parent:"C:\\Research", entries:[file("archive.csv", pickerFolder + "\\archive.csv")]}],
    [remoteHome, {parent:"/home", entries:[directory("analyses", remoteFolder)]}],
    [remoteFolder, {parent:"/srv", entries:[file("结果.txt", remoteFile)]}],
  ]);
  const listCalls = [];
  let pickerStart;
  let delayLocalRefresh = false;
  let releaseLocalRefresh;
  let delayNotes = false;
  let releaseNotes;
  const invoke = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = async (command, args) => {
    if (command === "workspace_list_files") {
      const {host, path} = args;
      listCalls.push({host, path});
      const target = host === remoteHost ? path || remoteHome : path;
      const listing = listings.get(target);
      if (!listing || (target.startsWith("/") ? host !== remoteHost : host !== null)) {
        throw Error("Unknown fixture listing " + JSON.stringify(args));
      }
      const response = {path:target, ...listing, truncated:false};
      if (delayNotes && target === notes) {
        delayNotes = false;
        return new Promise(resolve => { releaseNotes = () => resolve(response); });
      }
      if (delayLocalRefresh && host === null && target === pickerFolder) {
        delayLocalRefresh = false;
        return new Promise(resolve => { releaseLocalRefresh = () => resolve(response); });
      }
      return response;
    }
    if (command === "workspace_preview_file") {
      if (args.host !== remoteHost || args.path !== remoteFile) throw Error("Unexpected preview location");
      return {kind:"text", content:previewText, truncated:true};
    }
    if (command === "select_project_folder") {
      pickerStart = args?.initialDirectory;
      return pickerFolder;
    }
    return invoke(command, args);
  };

  try {
    window.KagentNavigation.openWorkspace({name:"文件测试", path:project});
    await window.KagentFleet.connectHost(remoteHost, "remote/kagent_tmux.py");
    const pane = get("workspace-tools");
    const toggle = get("app-tools-toggle");
    const filesTab = get("tools-tab-files");
    const terminalsTab = get("tools-tab-terminals");
    const path = get("files-path");
    const host = get("tools-host");
    const draft = get("chat-question");
    const rect = id => get(id).getBoundingClientRect();
    const visible = node => node && node.getClientRects().length;
    const row = name => [...get("files-list").querySelectorAll("button")]
      .find(button => visible(button) && button.textContent.includes(name));
    const setField = (input, value, event = "input") => {
      input.value = value;
      input.dispatchEvent(new Event(event, {bubbles:true}));
    };
    const show = async (name, folder) => {
      await waitFor(() => path.value === folder && row(name), `${name} appears in ${folder}`);
    };
    const checkTogglePlacement = () => {
      const titlebar = rect("app-command-bar");
      const heading = rect("chat-heading");
      const header = get("chat-heading").closest(".chat-bar").getBoundingClientRect();
      const button = toggle.getBoundingClientRect();
      const center = box => box.top + box.height / 2;
      check(button.height > 0 && button.top >= titlebar.bottom - 1 && Math.abs(center(button) - center(heading)) <= 2 &&
        button.left >= heading.right && button.right >= header.right - 16 && button.right <= header.right + 1 &&
        toggle.contains(document.elementFromPoint(button.left + button.width / 2, center(button))),
        "the sidebar toggle is clickable at the right edge of the research discussion header, below the titlebar");
    };

    check(toggle && pane && !visible(pane) && !listCalls.length && !get("files-toggle") && !get("terminals-toggle"),
      "workspace starts with one tools toggle and the sidebar collapsed and idle");
    checkTogglePlacement();
    const closedChat = rect("chat-dock");
    setField(draft, "保留的草稿");
    toggle.click();
    await show("notes", project);
    const paneRect = rect("workspace-tools");
    const openChat = rect("chat-dock");
    check(visible(pane) && toggle.getAttribute("aria-expanded") === "true" && paneRect.right <= innerWidth + 1 &&
      filesTab.getAttribute("aria-selected") === "true" && !visible(get("fleet-workspace")),
      "the research discussion header toggle starts on Files and shows only its tab panel");
    const selectWithKey = (tab, key) => {
      tab.focus();
      tab.dispatchEvent(new KeyboardEvent("keydown", {key, bubbles:true, cancelable:true}));
    };
    selectWithKey(filesTab, "ArrowRight");
    check(document.activeElement === terminalsTab && terminalsTab.getAttribute("aria-selected") === "true" &&
      visible(get("fleet-workspace")) && !visible(get("files-pane")) && visible(get("local-terminal")),
      "Arrow Right switches to the Terminals tab and shows the local machine by default");
    selectWithKey(terminalsTab, "ArrowLeft");
    check(document.activeElement === filesTab && filesTab.getAttribute("aria-selected") === "true", "Arrow Left returns focus and selection to Files");
    await show("notes", project);

    if (innerWidth < 1000) {
      check(Math.abs(paneRect.width - innerWidth) <= 1 && getComputedStyle(get("chat-dock")).visibility === "hidden" &&
        get("chat-dock").inert && document.documentElement.scrollWidth <= innerWidth,
        "compact tools fill the content area without exposing offscreen chat controls or scrolling horizontally");
      path.focus();
      path.dispatchEvent(new KeyboardEvent("keydown", {key:"Escape", bubbles:true, cancelable:true}));
      await waitFor(() => !visible(pane) && document.activeElement === toggle,
        "Escape closes compact tools and restores focus to the discussion header toggle");
      checkTogglePlacement();
      check(draft.value === "保留的草稿" && !get("chat-dock").inert && visible(draft),
        "closing tools restores the chat and preserves the unsent message");
      toggle.click();
      selectWithKey(filesTab, "F10");
      const menu = get("app-menu-file");
      check(document.activeElement === menu, "the compact tools keep the titlebar accessible");
      menu.dispatchEvent(new KeyboardEvent("keydown", {key:"Escape", bubbles:true, cancelable:true}));
      check(!visible(pane) && document.activeElement === toggle, "Escape from a titlebar menu returns focus to the discussion header toggle");
      toggle.click();
      get("tools-close").click();
      check(!visible(pane) && document.activeElement === toggle, "the compact close button returns focus to the discussion header toggle");
    } else {
      checkTogglePlacement();
      check(openChat.right <= paneRect.left + 1 && openChat.width < closedChat.width && rect("chat-send").bottom <= innerHeight + 1,
        "wide file pane docks beside the chat and leaves the send button inside the viewport");
      const resize = get("tools-resize");
      selectWithKey(resize, "ArrowLeft");
      check(rect("workspace-tools").width > paneRect.width && rect("chat-dock").right <= rect("workspace-tools").left + 1,
        "the keyboard resizer widens the dock without covering the chat");
      selectWithKey(resize, "ArrowRight");
      check(Math.abs(rect("workspace-tools").width - paneRect.width) <= 1, "reversing the keyboard resize restores the prior width");
      const filter = get("files-filter");
      const readsBeforeFilter = listCalls.length;
      setField(filter, "readme");
      check(row("README.md") && !row("notes") && listCalls.length === readsBeforeFilter,
        "filter matches case-insensitively without another listing");
      setField(filter, "");
      check(row("README.md").querySelector('[data-kind="markdown"]') && row("notes").getAttribute("aria-expanded") === "false",
        "Markdown and collapsed directories have distinct file-tree icons");
      row("notes").click();
      await show("笔记.txt", project);
      check(row("README.md") && row("notes").getAttribute("aria-expanded") === "true" &&
        row("笔记.txt").getAttribute("aria-level") === "2", "opening a folder keeps its siblings and reveals indented children");
      selectWithKey(row("data"), "ArrowRight");
      await show("counts.csv", project);
      check(row("counts.csv").querySelector('[data-kind="table"]') && row("counts.csv").getAttribute("aria-level") === "3",
        "nested data files have a distinct table icon");
      selectWithKey(row("counts.csv"), "ArrowLeft");
      check(document.activeElement === row("data"), "Left on a leaf returns focus to its parent");
      const expandedReads = listCalls.length;
      setField(filter, "counts");
      check(row("notes") && row("data") && row("counts.csv") && !row("README.md") && !row("笔记.txt") &&
        listCalls.length === expandedReads, "filter keeps matching paths across expanded folders without network reads");
      setField(filter, "");
      delayNotes = true;
      get("files-refresh").click();
      await waitFor(() => releaseNotes && row("notes"), "refresh reloads an expanded folder lazily");
      selectWithKey(row("notes"), "ArrowLeft");
      releaseNotes();
      await new Promise(resolve => setTimeout(resolve, 0));
      check(!row("data") && !row("笔记.txt") && row("README.md"), "collapsing a branch hides only its descendants");
      selectWithKey(row("notes"), "ArrowRight");
      await show("counts.csv", project);
      setField(path, notes);
      path.form.requestSubmit();
      await show("笔记.txt", notes);
      get("files-parent").click();
      await show("notes", project);
      get("files-pick").click();
      await show("archive.csv", pickerFolder);
      check(pickerStart === project, "native local picker starts at the file pane's current folder");
      delayLocalRefresh = true;
      get("files-refresh").click();
      check(releaseLocalRefresh, "a local refresh is in flight while the user changes hosts");
      setField(host, remoteHost, "change");
      const watch = window.resourceCalls.find(request => request.name === "watch_resources" && request.host === remoteHost);
      check(watch && !listCalls.some(call => call.host === remoteHost), "SSH browsing waits for the registered host");
      watch.resolve(81);
      await show("analyses", remoteHome);
      releaseLocalRefresh();
      await new Promise(resolve => setTimeout(resolve, 0));
      check(host.value === remoteHost && path.value === remoteHome && row("analyses") && !row("archive.csv"),
        "a local listing that arrives after the SSH listing has loaded cannot replace it");
      setField(path, remoteFolder);
      path.form.requestSubmit();
      await show("结果.txt", remoteFolder);
      setField(host, "", "change");
      await show("archive.csv", pickerFolder);
      setField(host, remoteHost, "change");
      await show("结果.txt", remoteFolder);
      terminalsTab.click();
      check(host.value === remoteHost && visible(document.querySelector(`[aria-label="${remoteHost}"] .screen`)) && !visible(get("local-terminal")),
        "switching to Terminals uses the same selected SSH host and shows only its terminal");
      filesTab.click();
      await show("结果.txt", remoteFolder);
      row("结果.txt").click();
      const content = get("files-preview-content");
      await waitFor(() => visible(get("files-preview")) && content.textContent.includes(previewText),
        "selected SSH file opens in the preview without routing its path to the local host");
      check(!content.querySelector("strong") && draft.value === "保留的草稿", "preview treats file text as text and leaves the draft alone");
      const previewStatus = get("files-preview-status");
      const truncation = previewStatus.textContent;
      check(truncation.includes("仅显示文件开头"), "a partial preview tells the user that the file has more content");
      const clipboardWrites = [];
      Object.defineProperty(navigator, "clipboard", {configurable:true, value:{
        async writeText(value) { clipboardWrites.push(value); },
      }});
      get("files-copy").click();
      await waitFor(() => get("files-copy-status").textContent.includes("已复制"), "copying reports success separately from the preview");
      check(clipboardWrites.length === 1 && clipboardWrites[0] === remoteFile && previewStatus.textContent === truncation,
        "copy sends the exact selected file path and preserves the truncation notice");
      get("files-insert").click();
      check(draft.value === `保留的草稿\n\n文件路径（${remoteHost}）\n${remoteFile}` && !window.chatRequests.length,
        "inserting the reference preserves the draft and waits for the user to send it");
      terminalsTab.click();
      get("tools-close").click();
      check(!visible(pane) && document.activeElement === toggle, "closing the wide pane restores focus to its toggle");
      toggle.click();
      check(terminalsTab.getAttribute("aria-selected") === "true" && host.value === remoteHost,
        "the discussion header toggle reopens the last tab and selected host");
    }
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
};
