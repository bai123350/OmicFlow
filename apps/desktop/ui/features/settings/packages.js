"use strict";
(() => {
  const invoke = (command, args) => window.__TAURI__.core.invoke(command, args);
  const project = () => history.state?.project?.path || null;
  function element(tag, text, className) {
    const node = document.createElement(tag);
    if (text) node.textContent = text;
    if (className) node.className = className;
    return node;
  }
  function button(text, handler) {
    const node = element("button", text);
    node.type = "button";
    node.onclick = handler;
    return node;
  }
  function setup(host, plugins) {
    if (!host) return;
    const kind = plugins ? "plugin" : "skill";
    const title = plugins ? "已安装的插件" : "本机安装的技能";
    const heading = element("div", "", "profile-toolbar");
    const input = element("input");
    input.type = "file";
    input.accept = plugins ? ".zip" : ".md,.zip";
    input.hidden = true;
    const select = button(plugins ? "选择插件 ZIP…" : "选择 SKILL.md 或 ZIP…", () => input.click());
    heading.append(element("h3", title), select, input);
    const hint = element("p", plugins ?
      "选择 Wisp 或 Claude 格式的本机 ZIP，预览技能正文和 MCP 声明。安装后可将选定的 HTTPS 声明导入项目连接。" :
      "从本机导入 SKILL.md 或单个技能的 ZIP。可在安装时选择当前项目或所有项目，并为个别项目覆盖默认设置。", "setting-note");
    const preview = element("div", "", "package-preview");
    preview.hidden = true;
    const list = element("div", "", "package-list");
    const feedback = element("p", "", "research-settings-feedback");
    feedback.setAttribute("role", "status");
    const retry = button("重新读取", () => load());
    retry.hidden = true;
    const format = element("details", "", "package-format");
    format.append(element("summary", plugins ? "插件清单格式" : "SKILL.md 格式"));
    if (plugins) {
      format.append(element("p", "在 ZIP 中保存 .wisp-plugin/plugin.json，并将技能正文放在 skills/claim-review/SKILL.md。"),
        element("pre", JSON.stringify({schema:"wisp.plugin.v1",id:"review-methods",display_name:"证据复核",
          version:"1.0.0",skills:["skills/claim-review"]}, null, 2)));
    } else {
      format.append(element("pre", "---\nname: claim-review\ndescription: 检查材料中每项主张的证据。\n---\n逐项列出原文主张、支持材料及证据缺口。"));
    }
    host.append(heading, hint, format, preview, list, feedback, retry);
    let generation = 0, locked = false, confirmedDelete = null, draft = null, rows = [], loadedProject;

    function say(message, failed = false) {
      feedback.textContent = message;
      feedback.dataset.error = String(failed);
    }
    function clearDraft() { draft = null; preview.replaceChildren(); preview.hidden = true; }
    function lock(value) {
      locked = value;
      host.querySelectorAll("button,input,select").forEach(node => {
        node.disabled = value || node.dataset.requiresProject === "true" && !project();
      });
    }
    function details(pkg, source) {
      const panel = element("details");
      panel.append(element("summary", plugins && pkg.declarations?.length ? "查看插件内容与连接声明" : source ? "查看技能正文" : "查看技能与来源"));
      const meta = element("p", [pkg.source, pkg.version, "SHA-256 " + pkg.sha256].filter(Boolean).join(" · "), "settings-path");
      panel.append(meta);
      for (const skill of pkg.skills) {
        panel.append(element("strong", skill.name), element("p", skill.description));
        if (source) panel.append(element("pre", skill.body));
      }
      for (const entry of pkg.declarations || []) {
        panel.append(element("strong",entry.name),element("p",[entry.endpoint,entry.issue].filter(Boolean).join(" · "),"setting-note"));
      }
      return panel;
    }
    function configure(row, scope, enabled) {
      return run(async () => {
        const path = project();
        if (loadedProject !== path || (scope === "project" && !path)) return;
        await invoke("set_skill_package_enabled", {key:row.key, expectedDigest:row.sha256,
          scope, projectPath:scope === "project" ? path : null, enabled});
        if (path === project() && await load()) say("已更新技能作用域。");
      });
    }
    async function run(action) {
      if (locked) return;
      lock(true);
      try { await action(); } catch(e) { say(String(e), true); retry.hidden = false; }
      finally { lock(false); }
    }
    function render() {
      const relevant = rows.filter(row => row.kind === kind || !plugins && row.kind === "plugin" && row.skills.length);
      list.replaceChildren(...relevant.map(row => {
        const managed = !plugins && row.kind === "plugin";
        const card = element("article", "", "profile-connection");
        card.dataset.packageKey = row.key;
        card.dataset.packageScope = row.scope || "library";
        card.append(element("h4", row.title), element("p", row.description, "setting-note"));
        if (managed) {
          const names = row.skills.map(s => s.name).join("、");
          card.append(element("p", "插件管理 · " + names), button("管理插件", () => window.KagentSettings.open("plugins")));
          return card;
        }
        const local = row.scope === "project";
        if (!plugins) {
          const location = local ? "当前项目副本" : row.scope === "global" ? "所有项目共用副本" : "本机资料库副本";
          const inherited = row.project_override == null ? "继承全局默认" : "项目覆盖";
          const state = row.shadowed_by ? "同名技能优先来自 " + row.shadowed_by :
            (project() ? inherited + " · " : "全局默认 · ") + (row.enabled ? "启用" : "停用");
          card.append(element("p", location + " · " + state, "package-scope"));
        }
        card.append(details(row, false));
        const actions = element("div", "", "package-actions");
        const toggle = button(row.enabled ? "在当前项目停用" : "在当前项目启用", () => run(async () => {
          const path = project();
          if (!path || path !== loadedProject) return;
          await invoke("set_skill_package_enabled", {projectPath:path, key:row.key, expectedDigest:row.sha256, enabled:!row.enabled});
          if (await load() && path === project()) say(row.enabled ? "已在当前项目停用。" : "已在当前项目启用。");
        }));
        toggle.dataset.requiresProject = "true";
        toggle.disabled = !project();
        const copyKey = JSON.stringify([row.key,row.scope]);
        if (!row.blocked && plugins && row.skills.length) actions.append(toggle);
        if (!row.blocked && plugins && row.declarations?.length) {
          const review=button("预览项目连接导入",()=>{
            if(project() && project()===loadedProject) window.KagentMcpImports.openPlugin(row.key,row.title);
          });
          review.dataset.requiresProject="true";review.disabled=!project();actions.append(review);
        }
        if (!row.blocked && !plugins) {
          if (project() && row.preferred !== false) {
            actions.append(button(row.enabled ? "在当前项目停用" : "在当前项目启用", () => configure(row,"project",!row.enabled)));
            if (row.project_override != null) actions.append(button("恢复继承", () => configure(row,"project",null)));
          }
          if (local) {
            actions.append(button("提升为全局技能", () => run(async () => {
              const path = project(); if (!path || path !== loadedProject) return;
              await invoke("promote_skill_package", {projectPath:path,key:row.key,expectedDigest:row.sha256});
              if (path === project() && await load()) {
                const shared=rows.find(item=>item.key===row.key && item.scope==="global");
                say(shared?.global_enabled ? "全局副本已启用，当前项目副本仍保留。" : "已保留同名全局副本及其停用设置。");
              }
            })));
          } else {
            actions.append(button(row.global_enabled ? "关闭全局默认" : "对所有项目启用", () => configure(row,"global",!row.global_enabled)));
          }
        }
        if (confirmedDelete === copyKey) {
          actions.append(button("确认卸载", () => run(async () => {
            const path=project(); if (loadedProject!==path || local && !path) return;
            await invoke("remove_skill_package", {key:row.key, expectedDigest:row.sha256,
              scope:row.scope || "library", projectPath:local ? path : null});
            confirmedDelete = null; if (path===project() && await load()) say(local ? "已移除当前项目副本。" : "已卸载本机副本。");
          })), button("取消", () => { confirmedDelete = null; render(); }));
        } else {
          actions.append(button(local ? "移除项目副本" : "卸载", () => { confirmedDelete = copyKey; render(); }));
        }
        card.append(actions);
        return card;
      }));
      if (!relevant.length) list.append(element("p", "尚未安装" + (plugins ? "插件。" : "本机技能。"), "setting-note"));
    }
    async function load() {
      const path = project(), token = ++generation;
      if (path !== loadedProject) { clearDraft(); rows = []; list.replaceChildren(); }
      try {
        const values = await invoke("list_skill_packages", {projectPath:path});
        if (path !== project() || token !== generation) return false;
        rows = values; loadedProject = path; confirmedDelete = null; retry.hidden = true; render();
        return true;
      } catch (e) {
        if (token === generation) { say(String(e), true); retry.hidden = false; }
        return false;
      }
    }
    input.onchange = () => run(async () => {
      const file = input.files[0];
      input.value = "";
      if (!file) return;
      clearDraft();
      const path=project(), start=generation;
      if (!file.size || file.size > 2 * 1024 * 1024) throw Error("请选择不超过 2 MiB 的文件。");
      const bytes = Array.from(new Uint8Array(await file.arrayBuffer()));
      const result = await invoke("preview_skill_package", {source:file.name, bytes, projectPath:path});
      if (path!==project() || start!==generation) return;
      const pkg = result.package;
      if (pkg.kind !== kind) throw Error(plugins ? "请在「技能」页导入独立技能。" : "请在「插件」页导入该插件。");
      draft = {result, bytes, source:file.name, path};
      say("");
      const scope = element("select");
      scope.setAttribute("aria-label","安装范围");
      for (const [value,label] of [["library","本机资料库"],["project","当前项目副本"],["global","所有项目共用副本"]]) {
        if (value==="project" && !path) continue;
        const choice=element("option",label); choice.value=value; scope.append(choice);
      }
      const target = () => plugins ? "library" : scope.value;
      const previous = () => target()==="project" ? result.previous_project_digest : result.previous_digest;
      const confirm = button("", () => run(async () => {
        if (!draft || draft.path!==project()) return;
        const {result,bytes,source} = draft;
        const level=target();
        await invoke("install_skill_package", {source, bytes, expectedDigest:result.package.sha256, previousDigest:previous() ?? null,
          scope:level,projectPath:level==="project" ? path : null});
        clearDraft(); if (path===project() && await load()) say(level==="project" ? "已安装当前项目副本。" :
          level==="global" ? "已安装所有项目共用副本。" : "已保存到本机资料库。");
      }));
      const impact=element("small","","setting-note");
      scope.onchange=()=>{
        confirm.textContent=previous() ? "确认替换已安装版本" : "确认安装";
        impact.textContent=previous() ? (target()==="project" ? "替换当前项目的副本，保留项目启用设置。" :
          "替换会更新所有使用这一副本的项目。项目专用副本可保留不同的内容。") :
          (target()==="project" ? "安装后在当前项目启用。" : target()==="global" ?
            "安装后默认对所有项目启用。单个项目可覆盖此设置。" : "安装后可按需选择启用范围。");
      };
      scope.onchange();
      const actions = element("div", "", "package-actions");
      actions.append(confirm, button("取消安装", clearDraft));
      preview.replaceChildren(element("h4", "预览 · " + pkg.title), element("p", pkg.description), details(pkg, true), actions);
      if (!plugins) {
        const label=element("label","安装范围","package-install-scope");
        label.append(scope,impact);preview.insertBefore(label,actions);
      }
      preview.hidden = false;
    });
    document.addEventListener("kagent:settings-tab", event => {
      if (event.detail === (plugins ? "plugins" : "skills")) { say(""); load(); }
    });
    const reloadVisible = () => {
      ++generation;
      clearDraft();
      if (!host.closest("section").hidden && document.getElementById("workspace-settings").open) load();
    };
    document.addEventListener("kagent:project-opened", reloadVisible);
    document.addEventListener("kagent:workspace-left", reloadVisible);
  }
  setup(document.getElementById("plugin-packages"), true);
  setup(document.getElementById("direct-skill-packages"), false);
})();
