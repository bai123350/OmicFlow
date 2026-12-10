module.exports = async function checkSettingsLayout() {
  const dialog = document.getElementById("workspace-settings");
  const content = dialog.querySelector(".settings-content");
  const rail = dialog.querySelector(".settings-rail");
  const tabs = [...rail.querySelectorAll("[data-settings-tab]")];
  const sections = [...content.querySelectorAll(":scope > [data-settings-section]")];
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
  const project = {name:"站点复核",path:"C:\\Research\\Sites\\" + "replicate-".repeat(14) + "observations"};
  const modelId = "coastalstation".repeat(14);
  const measure = {bytes:32140,files:4,unreadable:0,skipped_links:0};
  const route = {mode:"system"};
  const rules = {model:true,acp:true,powershell:true,hooks:true};
  const counts = {calls:6,remote_calls:6,reported_calls:6,input:1060,output:230,cached:0};
  try {
    const shipped = await fetch("/fixtures/workflow-templates").then(response => response.json());
    const snapshots = {
      list_workflow_templates:shipped.map(item => ({...item,steps:item.steps.map(step => ({depends_on:[],specialist_id:null,...step}))})),
      list_specialists:[{id:"methods-reviewer",name:"研究方法审读",instructions:"检查重复实验的观测条件。",builtin:true}],
      list_local_tools:[{tool:"python",available:true,saved:null,detected:project.path+"\\python.exe"}],
      get_project_directory_default:{path:null,available:true},get_general_notice_settings:{failed:true,completed:true},
      network_settings:{model:route,mcp:route,code:route,mirrors:{conda:"",python:"",ca_bundle:""}},
      get_session_context:{dialogue:10,compact:true},get_pet_settings:{enabled:false,visible:false,size:"medium",corner:"bottom_right"},
      list_acp_agents:[],get_project_context:{text:"核对单位。",revision:2,session_id:1,session_revision:2,source:"settings",masked:false},
      get_hook_settings:{revision:0,config:{summary:false,min_failures:2,failure_percent:50,hooks:[]},trusted_digest:null,recent:[]},
      get_user_habits:{revision:0,entries:[]},list_custom_mcp:[],list_skill_packages:[],
      get_browser_settings:{settings:{browser:"system",auto_open:false,preferred:[],blocked:[]},available:["system"]},
      list_service_credentials:{supported:true,items:[{scope:"openalex",variable:"OPENALEX_API_KEY",name:"OpenAlex",stored:false,from_env:false}]},
      remote_access_status:{running:false},get_project_permissions:{defaults:rules,effective:rules,rules:{model:null,acp:null,powershell:null,hooks:null},revision:0},
      read_storage_overview:{app_path:project.path,app:measure,project:measure,conversations:1,usage_calls:6},
      get_model_api_route:{base_url:"https://api.deepseek.com",route:null,loopback:false},
      read_token_usage:{totals:counts,groups:[],models:[{provider:"deepseek",model:"deepseek-chat",...counts}],recent_days:[],more:false},
      get_app_update_status:{current_version:"0.1.0",phase:"unconfigured",version:null,notes:null},
    };
    const invoke = window.__TAURI__.core.invoke;
    window.__TAURI__.core.invoke = (name,args) => Object.hasOwn(snapshots,name) ? Promise.resolve(structuredClone(snapshots[name])) : invoke(name,args);
    window.addedModels.push({provider:"custom",model:modelId,base_url:"https://models.example.test/v1"});
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    document.querySelector('[data-library="settings"]').click();
    check(dialog.open && tabs.length === sections.length,"every settings category has a page");
    for (const theme of ["dark","light"]) {
      window.dispatchEvent(new CustomEvent("kagent:theme",{detail:theme}));
      for (const tab of tabs) {
        const name = tab.dataset.settingsTab;
        tab.scrollIntoView({block:"nearest"});
        tab.click();
        await frame();
        const visible = sections.filter(section => section.checkVisibility());
        check(visible.length === 1 && visible[0].dataset.settingsSection === name && tab.getAttribute("aria-current") === "page",
          "one section matches the selected navigation item: " + name);
        if (name === "agent") {
          const presets = document.querySelector("#agent-form [role=group]").getBoundingClientRect();
          const value = document.getElementById("agent-iterations").getBoundingClientRect();
          check(value.left >= presets.right - 1 && Math.min(value.bottom,presets.bottom) > Math.max(value.top,presets.top),
            "the iteration presets and their numeric value share a visible row");
        }
        if (name === "models") {
          document.querySelector('.profile-model [aria-label^="编辑 · "]').click();
          const title = document.getElementById("settings-profile-editor-title");
          const text = document.createRange();
          text.selectNodeContents(title);
          check(title.textContent.includes(modelId) && text.getClientRects().length > 1 &&
            text.getBoundingClientRect().right <= content.getBoundingClientRect().right + 1,
            "long unbroken model IDs wrap within the editor");
        }
        check(rail.scrollWidth <= rail.clientWidth + 1 && content.scrollWidth <= content.clientWidth + 1,
          "navigation and content must fit in " + theme + " on " + name + ", overflow " + (content.scrollWidth-content.clientWidth));
        const controls = [...visible[0].querySelectorAll("input,textarea,select,button,summary")].filter(el => el.checkVisibility());
        const last = controls.at(-1);
        if (last) {
          last.scrollIntoView({block:"nearest",inline:"nearest"});
          const box = last.getBoundingClientRect(), pane = content.getBoundingClientRect();
          check(box.right <= pane.right + 1 && box.left >= pane.left - 1 && box.bottom <= innerHeight + 1 && box.top >= -1,
            "the final control remains reachable on " + name);
        }
      }
    }
    await fetch("/report",{method:"POST",body:"ok"});
  } catch (error) {
    await fetch("/report",{method:"POST",body:String(error.stack || error)});
  }
};
