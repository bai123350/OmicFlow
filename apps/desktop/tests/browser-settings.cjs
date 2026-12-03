module.exports = async function checkBrowserSettings() {
  const get = id => document.getElementById(id);
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const check = (result, message) => { if (!result) throw Error(message); };
  let settings = {browser:"system",auto_open:false,preferred:[],blocked:[]};
  const actions = [];
  const original = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = async (command, args) => {
    if (command === "get_browser_settings") return {settings:structuredClone(settings),available:["system","edge"]};
    if (command === "save_browser_settings") {
      settings = structuredClone(args.settings);
      return {settings:structuredClone(settings),available:["system","edge"]};
    }
    if (command === "open_preferred_research_source") {
      actions.push(structuredClone(args));
      return true;
    }
    if (command === "open_literature_doi") throw Error("doi.org · 单位约定");
    return original(command,args);
  };
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace();
    window.KagentSettings.open("browser");
    await tick();
    check(!get("browser-fields").disabled && get("browser-choice").options.length === 2, "only available browser choices are offered");
    get("browser-choice").value = "edge";
    get("browser-auto").checked = true;
    get("browser-add-block").click();
    const row = get("browser-blocked").firstElementChild;
    row.children[0].value = "doi.org"; row.children[1].value = "单位约定";
    get("browser-preferred").value = "pubmed.ncbi.nlm.nih.gov\narxiv.org";
    get("browser-form").requestSubmit(); await tick();
    check(settings.browser === "edge" && settings.auto_open && settings.blocked[0].reason === "单位约定" && settings.preferred[1] === "arxiv.org", "browser, automatic opening and both domain lists reach persistence");
    get("settings-back").click(); await tick();
    window.KagentSettings.open("browser"); await tick();
    check(get("browser-blocked").firstElementChild.children[0].value === "doi.org" && get("browser-auto").checked, "reopening restores saved policy");
    get("settings-back").click(); await tick();
    const question = get("chat-question");
    question.value = "检索文献：图结构";
    question.dispatchEvent(new Event("input"));
    get("chat-form").requestSubmit(); await tick();
    const request = window.chatRequests.at(-1);
    const urls = ["https://doi.org/10.1234/graph","https://pubmed.ncbi.nlm.nih.gov/123/"];
    request.complete({request_id:request.requestId,user:request.question,answer:"文献检索结果\nDOI：" + urls[0],source_urls:urls,mode:"local",action:"literature_search",evidence:[]});
    await tick();
    check(actions.length === 1 && actions[0].automatic && actions[0].urls.join() === urls.join(), "a new research response supplies exactly its host-recorded sources");
    const turn = get("chat-log").lastElementChild;
    turn.querySelector(".preferred-source").click(); await tick();
    check(actions.length === 2 && !actions[1].automatic, "the manual preferred source also uses native policy");
    turn.querySelector(".doi-source").click(); await tick();
    check(turn.textContent.includes("单位约定"), "individual legacy DOI actions surface a domain rule's reason");
    document.dispatchEvent(new Event("kagent:history-updated")); await tick();
    check(actions.length === 2, "refreshing history never auto-opens an existing receipt again");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch(error) { await fetch("/report",{method:"POST",body:String(error.stack || error)}); }
};
