module.exports = async function checkSkillPackages() {
  const panel = document.getElementById("plugin-packages");
  const skills = document.getElementById("direct-skill-packages");
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const wait = async check => {
    for (let i = 0; i < 60; i++) { if (check()) return; await tick(); }
    throw Error("技能包状态未更新");
  };
  const check = (value, message) => { if (!value) throw Error(message); };
  const click = (node, label) => [...node.querySelectorAll("button")].find(b => b.textContent === label).click();
  const pkg = {key:"plugin:research",kind:"plugin",title:"Evidence review",description:"Review evidence.",
    source:"research.zip",sha256:"abc",version:"1.0.0",skills:[{name:"verify",description:"Review methods.",body:"Look for missing evidence."}]};
  const original = window.__TAURI__.core.invoke;
  const path = "C:\\fixture-study";
  let installed = false, enabled = false, saves = 0;
  window.__TAURI__.core.invoke = async (command, args) => {
    if (command === "list_skill_packages") return installed ? [{...pkg,enabled}] : [];
    if (command === "preview_skill_package") {
      check(args.source === "research.zip" && args.bytes.length === 3, "selected local file reached preview");
      return {package:pkg, previous_digest:null};
    }
    if (command === "install_skill_package") {
      check(args.expectedDigest === pkg.sha256 && args.previousDigest === null, "install bound to reviewed artifact");
      installed = true; saves++; return;
    }
    if (command === "set_skill_package_enabled") {
      check(args.projectPath === path && args.expectedDigest === pkg.sha256, "activation bound to project and revision");
      enabled = args.enabled; return;
    }
    if (command === "remove_skill_package") {installed = false; return;}
    return original(command, args);
  };
  try {
    history.replaceState({...history.state,project:{name:"Fixture",path}}, "");
    window.KagentSettings.open("plugins");
    const input = panel.querySelector("input[type=file]");
    const transfer = new DataTransfer();
    transfer.items.add(new File([new Uint8Array([1,2,3])], "research.zip"));
    input.files = transfer.files;
    input.dispatchEvent(new Event("change"));
    await wait(() => !panel.querySelector(".package-preview").hidden);
    check(saves === 0 && panel.querySelector(".package-preview").textContent.includes(pkg.skills[0].body), "preview exposes the chosen text before installation");
    click(panel, "确认安装"); await wait(() => Boolean(panel.querySelector("[data-package-key]")));
    click(panel, "在当前项目启用"); await wait(() => panel.querySelector(".package-list").textContent.includes("在当前项目停用"));
    window.KagentSettings.open("skills"); await wait(() => skills.textContent.includes("verify"));
    check(skills.textContent.includes("管理插件"), "plugin-provided skill is listed under its owning package");
    click(skills, "管理插件"); await wait(() => !panel.closest("section").hidden);
    click(panel, "卸载"); click(panel, "取消");
    check(installed, "dismissed uninstall kept the package");
    click(panel, "卸载"); click(panel, "确认卸载"); await wait(() => !panel.querySelector("[data-package-key]"));
    check(!installed && saves === 1, "explicit uninstall removed the installed revision");
    await fetch("/report", {method:"POST",body:"ok"});
  } catch (e) {await fetch("/report", {method:"POST",body:String(e.stack || e)});}
};
