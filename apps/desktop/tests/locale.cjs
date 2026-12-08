module.exports = async function checkDesktopLocale() {
  const get = id => document.getElementById(id);
  const check = (condition, message) => { if (!condition) throw Error(message); };
  const report = body => fetch("/report", {method:"POST", body});
  const until = async (ready, message) => {
    for (let attempt = 0; attempt < 100; attempt++) {
      if (ready()) return;
      await new Promise(resolve => setTimeout(resolve, 30));
    }
    throw Error(message);
  };
  const home = () => get("project-page").contentDocument;
  try {
    await until(() => home()?.querySelector("#project-heading"), "the project home loads");
    const language = get("settings-language");
    check(language, "settings offers a language selector");
    if (sessionStorage.getItem("fixture.localeReload")) {
      await until(() => document.documentElement.lang === "en" && home()?.documentElement.lang === "en",
        "English persists in both documents after reload");
      check(language.value === "en" && get("general-title").textContent === "General", "settings remembers English");
      language.value = "zh-CN";
      language.dispatchEvent(new Event("change"));
      await until(() => home()?.documentElement.lang === "zh-CN", "the home switches back to Chinese");
      check(get("general-title").textContent === "常规" && document.documentElement.lang === "zh-CN",
        "the main document restores its original Chinese copy");
      await report("ok");
      return;
    }
    window.KagentSettings.open("general");
    check(language.value === "zh-CN", "the existing Chinese default is retained");
    language.value = "en";
    language.dispatchEvent(new Event("change"));
    await until(() => home()?.documentElement.lang === "en", "the home follows the live language setting");
    check(get("general-title").textContent === "General" && home().getElementById("project-heading").textContent === "Research projects",
      "the language switch translates settings and the project home");
    const search = get("settings-search");
    search.value = "interface language";
    search.dispatchEvent(new Event("input"));
    check([...get("settings-search-results").querySelectorAll("strong")].some(node => /interface language/i.test(node.textContent)),
      "the translated language control is searchable in English");
    get("workspace-settings").close();
    const invoke = window.__TAURI__.core.invoke;
    let pickerLanguage;
    window.__TAURI__.core.invoke = (command, args) => {
      if (command !== "select_project_folder") return invoke(command, args);
      pickerLanguage = args.language;
      return Promise.resolve(null);
    };
    home().getElementById("project-open").click();
    await until(() => pickerLanguage === "en", "the native folder picker receives the current language");
    window.__TAURI__.core.invoke = invoke;
    window.KagentNavigation.openWorkspace({name:"设置", path:"C:\\Research"});
    const draft = get("chat-question");
    draft.value = "文件";
    window.turns.push({user:"设置", answer:"文件", mode:"local", evidence:[]});
    get("chat-reload").click();
    await until(() => get("chat-log").querySelector(".chat-turn"), "history is restored in English");
    check(get("workspace-project-name").textContent === "设置" && draft.value === "文件" &&
      get("chat-log").querySelector(".chat-user").textContent === "设置" &&
      get("chat-log").querySelector(".chat-body:not(.chat-user)").textContent === "文件",
      "project names, drafts, prompts and saved answers remain literal");
    check(get("chat-heading").textContent.trim() === "Research chat", "the conversation uses English");
    window.KagentSettings.open("general");
    language.value = "zh-CN";
    language.dispatchEvent(new Event("change"));
    check(get("chat-heading").textContent.trim() === "科研对话" && draft.value === "文件",
      "switching in an open workspace restores Chinese and keeps the draft");
    language.value = "en";
    language.dispatchEvent(new Event("change"));
    sessionStorage.setItem("fixture.localeReload", "1");
    location.reload();
  } catch (error) {
    await report(String(error.stack || error));
  }
};
