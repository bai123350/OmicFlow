module.exports = async function checkCustomMcp() {
  const panel = document.querySelector("#custom-mcp-panel");
  function check(value, message) { if (!value) throw Error(message); }
  async function wait(read, label) {
    for (let i=0; i<100; i++) {if (read()) return; await new Promise(r=>setTimeout(r,5));}
    throw Error(label);
  }
  const find = label => [...panel.querySelectorAll("button")].find(n=>n.textContent === label);
  const path = "C:\\fixture-study", other = "C:\\second-fixture";
  const openProject = p => history.replaceState({...history.state,project:{name:"Fixture",path:p}}, "");
  const original = window.__TAURI__.core.invoke;
  let current, saved = 0, blockedList, release, imports=0, tests=0;
  window.__TAURI__.core.invoke = async (name, args) => {
    if(name==="preview_mcp_import"){
      check(args.projectPath===path && args.source.kind==="project","preview bound to selected project and local source");
      return {revision:"immutable-snapshot",entries:[
        {name:"public",endpoint:"https://source.example/mcp"},{name:"script",issue:"stdio 声明需单独配置。"}]};
    }
    if(name==="apply_mcp_import"){
      check(args.projectPath===path && args.revision==="immutable-snapshot" && JSON.stringify(args.selected)==="[0]","apply limited to the exact reviewed source and selected index");
      current={id:"imported",revision:1,title:"public",endpoint:"https://source.example/mcp",enabled:false,has_token:false,approved:[],tools:[]};
      imports++;return 1;
    }
    if (!name.endsWith("_custom_mcp") && !name.startsWith("set_custom_mcp_")) return original(name,args);
    if (name === "list_custom_mcp") {
      if (args.projectPath === other) return [];
      if (blockedList) return new Promise(resolve => {release = () => resolve(current ? [current] : []);});
      return current ? [current] : [];
    }
    check(args.projectPath === path, "write bound to the project that opened the editor");
    if (name === "save_custom_mcp") {
      check(args.revision === null && args.id === null && args.url === "https://index.example/mcp", "new connection payload");
      saved++;
      return current = {id:"test-mcp",revision:1,title:args.title,endpoint:args.url,enabled:false,has_token:false,approved:[],tools:[]};
    }
    check(args.revision === current.revision && args.id === current.id, "mutation uses the displayed revision");
    if (name === "test_custom_mcp") {tests++;return current = {...current,revision:2,tools:[
      {name:"search_papers",description:"Search public papers",eligible:true},
      {name:"edit_record",description:"Change record",eligible:false}]};}
    if (name === "set_custom_mcp_tools") {
      check(JSON.stringify(args.approved) === '["search_papers"]' && args.enabled, "only selected compatible tool enabled");
      return current = {...current,revision:3,approved:args.approved,enabled:true};
    }
    if (name === "remove_custom_mcp") {current = null;return;}
    throw Error("unexpected "+name);
  };
  try {
    openProject(path); window.KagentSettings.open("mcp");
    await wait(()=>!find("添加连接").disabled, "loaded project");
    find("添加连接").click();
    panel.querySelector("#custom-mcp-title").value = "<Sample index>";
    panel.querySelector("#custom-mcp-url").value = "https://index.example/mcp";
    find("保存连接").click(); await wait(()=>panel.querySelector("article"), "saved connection");
    check(panel.querySelector("h4").textContent === "<Sample index>" && !panel.querySelector("sample"), "name rendered as text");
    find("测试连接").click(); await wait(()=>panel.querySelector('[value="search_papers"]'), "discovered tools");
    check(panel.querySelector('[value="edit_record"]').disabled, "unsupported remote tools disabled");
    panel.querySelector('[value="search_papers"]').click(); panel.querySelector("[data-custom-mcp-enabled]").click();
    find("应用工具授权").click(); await wait(()=>panel.textContent.includes("已启用 · 1 项授权"),"activation saved");
    blockedList=true; window.KagentSettings.open("mcp"); await wait(()=>release,"old project read started");
    openProject(other); document.dispatchEvent(new CustomEvent("kagent:project-opened",{detail:{path:other}})); release();
    await wait(()=>panel.textContent.includes("尚未添加"),"other project loaded");
    check(!panel.querySelector("article"), "delayed previous project result did not leak");
    blockedList=false; openProject(path); window.KagentSettings.open("mcp"); await wait(()=>panel.querySelector("article"), "previous project reloaded");
    find("移除").click(); find("取消移除").click(); check(Boolean(current), "canceled removal preserved profile");
    find("移除").click(); find("确认移除").click(); await wait(()=>!panel.querySelector("article"),"removed binding");
    check(saved===1 && !current, "deleted only explicit connection");
    find("从项目 .mcp.json 导入").click();await wait(()=>!panel.querySelector("#custom-mcp-preview").hidden,"bound source preview");
    const choices=panel.querySelectorAll("#custom-mcp-preview input");
    check(choices.length===2 && !choices[0].checked && choices[1].disabled && find("确认导入所选连接").disabled,"explicit selection and no unsupported tool preselected");
    choices[0].click();find("确认导入所选连接").click();
    await wait(()=>panel.textContent.includes("已导入 1 个连接"),"applied selected source");
    check(imports===1 && tests===1 && !current.enabled && !current.approved.length,"import saved inert profile without testing or authorizing capabilities");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch(e) {await fetch("/report",{method:"POST",body:String(e.stack || e)});}
};
