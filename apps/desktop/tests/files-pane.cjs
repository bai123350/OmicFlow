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
    [notes, {parent:project, entries:[file("笔记.txt", notes + "\\笔记.txt")]}],
    [pickerFolder, {parent:"C:\\Research", entries:[file("archive.csv", pickerFolder + "\\archive.csv")]}],
    [remoteHome, {parent:"/home", entries:[directory("analyses", remoteFolder)]}],
    [remoteFolder, {parent:"/srv", entries:[file("结果.txt", remoteFile)]}],
  ]);
  const listCalls = [];
  let pickerStart;
  let delayLocalRefresh = false;
  let releaseLocalRefresh;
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
    window.KagentFleet.connectHost(remoteHost, "remote/kagent_tmux.py");
    const pane = get("files-pane");
    const toggle = get("files-toggle");
    const path = get("files-path");
    const host = get("files-host");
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

    check(toggle && pane && !visible(pane) && !listCalls.length, "workspace starts with file browsing collapsed and idle");
    const closedChat = rect("chat-dock");
    toggle.click();
    await show("notes", project);
    const paneRect = rect("files-pane");
    const openChat = rect("chat-dock");
    check(visible(pane) && toggle.getAttribute("aria-expanded") === "true" && paneRect.right <= innerWidth + 1,
      "file toggle opens the in-window pane");

    setField(draft, "保留的草稿");
    if (innerWidth < 1000) {
      check(Math.abs(closedChat.width - openChat.width) <= 1 && document.documentElement.scrollWidth <= innerWidth,
        "compact file drawer keeps the chat width and avoids horizontal overflow");
      path.focus();
      path.dispatchEvent(new KeyboardEvent("keydown", {key:"Escape", bubbles:true, cancelable:true}));
      await waitFor(() => !visible(pane) && document.activeElement === toggle, "Escape closes the compact drawer and restores focus");
      check(draft.value === "保留的草稿", "closing file browsing preserves the unsent message");
    } else {
      check(openChat.right <= paneRect.left + 1 && openChat.width < closedChat.width && rect("chat-send").bottom <= innerHeight + 1,
        "wide file pane docks beside the chat and leaves the send button inside the viewport");
      const terminals = get("terminals-toggle");
      terminals.click();
      const fleetRect = rect("fleet-workspace");
      check(fleetRect.height > 0 && fleetRect.bottom <= rect("chat-dock").top + 1 && fleetRect.right <= rect("files-pane").left + 1 &&
        rect("chat-send").bottom <= innerHeight + 1,
        "the wide file pane and terminals can stay open without overlapping each other or the composer");
      terminals.click();
      const filter = get("files-filter");
      const readsBeforeFilter = listCalls.length;
      setField(filter, "readme");
      check(row("README.md") && !row("notes") && listCalls.length === readsBeforeFilter,
        "filter matches case-insensitively without another listing");
      setField(filter, "");
      row("notes").click();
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
      get("files-close").click();
      check(!visible(pane) && document.activeElement === toggle, "closing the wide pane restores focus to its toggle");
    }
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
};
