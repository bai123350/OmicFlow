module.exports = async function notebook() {
  const find = selector => document.querySelector(selector);
  const check = (ok, msg) => { if (!ok) throw Error(msg); };
  const wait = async predicate => {
    for (let n = 0; n < 100; n++) {
      if (predicate()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error("Notebook did not settle: " + find("#professional-lab")?.textContent);
  };
  const fill = (selector, value) => {
    const field = find(selector);
    field.value = value;
    field.dispatchEvent(new Event(field.tagName === "SELECT" ? "change" : "input", {bubbles:true}));
  };
  try {
    await projectDocument();
    const project = {name:"Notebook", path:"C:\\Notebooks"};
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1,1);
    const original = window.__TAURI__.core.invoke;
    const calls = [];
    const scope = () => ({revision:0, live:null, book:{host:"",workdir:"",cells:[{id:crypto.randomUUID(),code:""}]}});
    const books = {python:scope(), r:scope()};
    window.KagentFleet.nodes = () => [{host:"desktop",local:true},{host:"research",local:false}];
    window.__TAURI__.core.invoke = async (cmd,args) => {
      if (cmd !== "interactive_notebook") return original(cmd,args);
      check(args.projectPath === project.path && args.sessionId === 1, "wrong project or session");
      const {language,action} = args.request;
      const data = books[language];
      calls.push(action.kind);
      if(action.kind==="rehearse"){
        check(action.revision===data.revision&&action.tolerance===0,"stale plan");
        return {host:"research",workdir:"/lab",language,order:[1,2],seconds:120,tolerance:0,dependencies:[],approval:"once",revision:data.revision};
      }
      if(action.kind==="reproduce"){
        check(action.approval==="once"&&!action.code,"unbound replay");
        return {rows:[{number:1,state:"failed",error:"NameError"},{number:2,state:"blocked"}]};
      }
      if (action.kind === "preview") {
        check(action.revision === data.revision, "preview revision changed");
        return {language,revision:data.revision,cells:action.selections.map(({id,code,output}) => {
          const index = data.book.cells.findIndex(c => c.id === id);
          const cell = data.book.cells[index];
          const excerpt = {id,number:index+1};
          if (code) excerpt.code = cell.code;
          if (output) excerpt.output = {historical:true,text:cell.output.text};
          return excerpt;
        })};
      }
      if (action.kind !== "load") check(action.revision === data.revision++, "wrong revision");
      if (action.kind === "save") {
        check(!action.cells.some(cell => "output" in cell || "stale" in cell), "webview supplied output");
        const first = data.book.cells[0];
        data.book = {host:action.host,workdir:action.workdir,cells:structuredClone(action.cells)};
        if (first.code === action.cells[0].code) data.book.cells[0].output = first.output;
        data.dependencies = [{upstream:[],conservative:false},{upstream:[1],conservative:false}];
      }
      if (action.kind === "run") {
        check(data.book.host === "research" && data.book.workdir === "/tmp" &&
          action.epoch === (data.live?.epoch || null), "wrong execution context");
        const cell = data.book.cells.find(c => c.id === action.id);
        check(!!cell?.code && !action.code, "run must refer to saved source");
        if (cell === data.book.cells[0] && data.book.cells[1].output) {
          data.book.cells[1].stale = true;
          data.book.cells[1].output = null;
        }
        cell.stale = false;
        data.live = {epoch:"kernel",count:(data.live?.count || 0)+1,variables:"x · int   42"};
        cell.output = {ok:true,epoch:"kernel",count:data.live.count,
          text:"<img id=unsafe-notebook> 42",image:"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/a8cAAAAASUVORK5CYII="};
      }
      if (action.kind === "reset") data.live = null;
      return structuredClone(data);
    };
    await wait(() => !find("#open-professional")?.hidden);
    window.OmicFlowLab.open("notebook");
    await wait(() => find(".nb-source:enabled"));
    check(!find('#nb-host option[value="desktop"]'), "desktop cannot be a compute target");
    fill("#nb-host", "research");
    fill("#nb-workdir", "/tmp");
    fill(".nb-source","x = 42");
    find("#nb-add").click();
    fill(".nb-cell:last-child .nb-source", "x");
    check(calls.join() === "load", "editing caused side effects");
    find("#nb-save").click();
    await wait(() => calls.length === 2 && find(".nb-run:enabled"));
    check(calls.join() === "load,save" && books.python.book.cells.length === 2, "save ran code");
    check(find(".nb-cell:last-child .nb-run").disabled && find(".nb-cell:last-child .nb-dependencies").textContent.includes("1"),
      "missing prerequisite in a stopped kernel");
    find(".nb-run").click();
    await wait(() => find(".nb-plot"));
    check(find("#nb-variables").textContent.includes("x · int") && !find("#unsafe-notebook") &&
      find(".nb-output").textContent.includes("<img") && find(".nb-plot").src.startsWith("data:image/png;base64,"),
      "variable or plot preview missing, or embedded untrusted HTML");
    fill(".nb-cell:last-child .nb-source","x + 1");
    check(find(".nb-cell:first-child .nb-output") && !find(".nb-cell:first-child .nb-dependencies").hidden,
      "editing hid unrelated results or failed to label the saved snapshot");
    find(".nb-cell:last-child .nb-run").click();
    await wait(() => find(".nb-cell:last-child .nb-plot"));
    check(calls.join() === "load,save,run,save,run", "unexpected replay");
    find(".nb-run").click();
    await wait(() => find(".nb-cell:last-child .nb-run:enabled") && !find(".nb-cell:last-child .nb-plot"));
    check(/重算|Recompute/.test(find(".nb-cell:last-child .nb-run").textContent) && books.python.live.count === 3,
      "rerunning upstream should mark the dependent cell without running it");
    window.confirm = () => true;
    find("#nb-reset").click();
    await wait(() => calls.at(-1) === "reset" && !find("#nb-variables").textContent.includes("x · int"));
    check(find(".nb-cell:last-child .nb-run").disabled, "historical output was treated as live");
    fill("#nb-language", "r");
    await wait(() => find(".nb-source:enabled")?.value === "");
    check(calls.at(-1) === "load" && !find(".nb-plot"), "R inherited Python output");
    fill("#nb-language", "python");
    await wait(() => find(".nb-source")?.value === "x = 42");
    const before=JSON.stringify(books.python);
    find("#nb-rehearse").click();
    await wait(()=>find("#nb-reproduce"));
    check(calls.at(-1)==="rehearse","preview executed code");
    find("#nb-reproduce").click();
    await wait(()=>find("#nb-rehearse").parentElement.textContent.includes("NameError"));
    check(!find("#nb-reproduce")&&JSON.stringify(books.python)===before,"replay altered original notebook");
    const dialog = find("#professional-lab");
    check(dialog.scrollWidth <= dialog.clientWidth+1, "overflow on narrow screens");
    check(find("#nb-preview").disabled && !find(".nb-share-code").checked && !find(".nb-share-output").checked,
      "sharing was pre-authorized");
    find(".nb-share-output").click();
    find("#nb-preview").click();
    await wait(() => find(".nb-share:not([hidden])"));
    const text = () => find(".nb-share pre").textContent;
    check(text().includes("unsafe-notebook") && !text().includes("x = 42") && !find("#unsafe-notebook") && !text().includes("iVBOR"),
      "output-only excerpt includes unapproved source, image or HTML");
    find(".nb-share-output").click();
    check(find(".nb-share").hidden && !text(), "selection changes left a stale preview");
    find(".nb-share-code").click();
    find("#nb-preview").click();
    await wait(() => find(".nb-share:not([hidden])"));
    const approved = text();
    check(approved.includes("x = 42") && !approved.includes("unsafe-notebook") && !approved.includes("x + 1") && !approved.includes("/tmp"),
      "code-only excerpt leaked output, another cell or the remote directory");
    find("#nb-attach").click();
    check(!dialog.open && find("#chat-notebook pre")?.textContent === approved && !window.chatRequests.length,
      "attachment changed the approved preview or auto-sent it");
    const composer = window.KagentComposerFiles;
    check(!composer.notebook({projectPath:"other",sessionId:1}) &&
      !composer.notebook({projectPath:project.path,sessionId:2}), "attachment leaked across chat scopes");
    find("#chat-notebook button").click();
    check(find("#chat-notebook").hidden && !find("#chat-notebook pre"), "removing an excerpt retained the payload");
    window.OmicFlowLab.open("notebook");
    await wait(() => find(".nb-share-code:enabled"));
    find(".nb-share-code").click();
    find("#nb-preview").click();
    await wait(() => find(".nb-share:not([hidden])"));
    find("#nb-attach").click();
    await window.KagentModels.configure({provider:"deepseek",model:"deepseek-chat"});
    fill("#chat-question","检索文献：test");
    check(find("#chat-send").disabled, "search would leak notebook to a literature provider");
    fill("#chat-question","x".repeat(8192));
    check(find("#chat-send").disabled, "oversized excerpt was allowed");
    fill("#chat-question","请分析这段代码");
    await wait(() => !find("#chat-send").disabled);
    find("#chat-form").requestSubmit();
    await wait(() => window.chatRequests.length);
    const sent = window.chatRequests.shift();
    check(sent.question === "请分析这段代码\n\n" + approved && sent.specialistId === "methods-reviewer" &&
      sent.projectPath === project.path && sent.sessionId === 1, "wrong snapshot or chat routing");
    sent.complete({user:sent.question,request_id:sent.requestId,answer:"```python cell=1\nx = 49\n```",action:"research",mode:"model",evidence:[]});
    await wait(() => find("#chat-notebook").hidden && !find("#chat-question").readOnly);
    window.OmicFlowLab.open("notebook");
    await wait(() => find(".nb-suggestion button:enabled"));
    const previousRuns = calls.filter(c => c === "run" || c === "save").length;
    check(find(".nb-source").value === "x = 42", "reply overwrote source without confirmation");
    window.confirm = () => false;
    find(".nb-suggestion button").click();
    check(find(".nb-source").value === "x = 42", "cancelled edit changed source");
    window.confirm = () => true;
    find(".nb-suggestion button").click();
    await wait(() => find(".nb-source:enabled")?.value === "x = 49");
    check(find("#nb-preview").disabled && books.python.book.cells[0].code === "x = 42" &&
      calls.filter(c => c === "run" || c === "save").length === previousRuns, "acceptance saved or executed code");
    find("#nb-reload").click();
    await wait(() => find(".nb-source:enabled")?.value === "x = 42" && find(".nb-suggestion button:enabled"));
    books.python.revision++;
    find(".nb-suggestion button").click();
    await wait(() => find(".nb-source:enabled") && find('[role="alert"].lab-error:not([hidden])'));
    check(find(".nb-source").value === "x = 42", "stale suggestion was applied over a concurrent change");
    find("#nb-reload").click();
    await wait(() => find(".nb-source:enabled") && !find(".nb-suggestion"));
    find(".nb-share-output").click();
    find("#nb-preview").click();
    await wait(() => find(".nb-share:not([hidden])"));
    const outputOnly = text();
    find("#nb-attach").click();
    books.python.revision++;
    books.python.book.cells[0].output.text = "future output";
    window.KagentChat.attachAssistant({kind:"acp",id:"reading-peer",title:"Reading peer"});
    fill("#chat-question","Review result");
    find("#chat-form").requestSubmit();
    await wait(() => window.chatRequests.length);
    const external = window.chatRequests.shift();
    check(external.acpId === "reading-peer" && !external.specialistId &&
      external.question === "Review result\n\n" + outputOnly && !external.question.includes("x = 42"),
      "explicit ACP recipient or immutable output-only grant was lost");
    external.complete({user:external.question,request_id:external.requestId,answer:"```python cell=1\nx = 123\n```",action:"research",mode:"model",evidence:[]});
    await wait(() => find("#chat-notebook").hidden && !find("#chat-question").readOnly);
    window.OmicFlowLab.open("notebook");
    await wait(() => find(".nb-source:enabled"));
    check(!find(".nb-suggestion"), "stale or output-only grants proposed changes to source");
    const previous = window.__TAURI__.core.invoke;
    let complete;
    window.__TAURI__.core.invoke = (cmd, args) => cmd === "interactive_notebook"
      ? new Promise(resolve => { complete = resolve; })
      : previous(cmd,args);
    find("#nb-reload").click();
    await wait(() => complete);
    find("#lab-close").click();
    check(!dialog.open, "pending load prevented closing the notebook");
    complete(books.python);
    await new Promise(resolve => setTimeout(resolve, 10));
    check(!find(".nb-source"), "stale response restored a closed notebook");
    window.__TAURI__.core.invoke = previous;
    window.OmicFlowLab.open("notebook");
    await wait(() => find(".nb-source")?.value === "x = 42");
    window.OmicFlowLab.update({projectPath:null,sessionId:null,turns:[]});
    check(!dialog.open && !find(".nb-source"), "project data persisted after closing");
    await fetch("/report", {method:"POST",body:"ok"});
  } catch(error) {
    await fetch("/report", {method:"POST",body:String(error.stack || error)});
  }
};
