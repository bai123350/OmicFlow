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
    const title = plugins ? "文本技能插件" : "本机安装的技能";
    const heading = element("div", "", "profile-toolbar");
    const input = element("input");
    input.type = "file";
    input.accept = plugins ? ".zip" : ".md,.zip";
    input.hidden = true;
    const select = button(plugins ? "选择插件 ZIP…" : "选择 SKILL.md 或 ZIP…", () => input.click());
    heading.append(element("h3", title), select, input);
    const hint = element("p", plugins ?
      "选择含 .wisp-plugin/plugin.json 的本机 ZIP。安装器保存清单与声明的 SKILL.md，按项目启用科研指令。含 MCP 服务器的插件需单独配置连接。" :
      "从本机导入含名称和说明的 SKILL.md，或包含单个技能的 ZIP。对项目启用后，研究助手可在合适的问题上调用它。", "setting-note");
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
      host.querySelectorAll("button,input").forEach(node => {
        node.disabled = value || node.dataset.requiresProject === "true" && !project();
      });
    }
    function details(pkg, source) {
      const panel = element("details");
      panel.append(element("summary", source ? "查看技能正文" : "查看技能与来源"));
      const meta = element("p", [pkg.source, pkg.version, "SHA-256 " + pkg.sha256].filter(Boolean).join(" · "), "settings-path");
      panel.append(meta);
      for (const skill of pkg.skills) {
        panel.append(element("strong", skill.name), element("p", skill.description));
        if (source) panel.append(element("pre", skill.body));
      }
      return panel;
    }
    async function run(action) {
      if (locked) return;
      lock(true);
      try { await action(); } catch(e) { say(String(e), true); retry.hidden = false; }
      finally { lock(false); }
    }
    function render() {
      const relevant = rows.filter(row => row.kind === kind || !plugins && row.kind === "plugin");
      list.replaceChildren(...relevant.map(row => {
        const managed = !plugins && row.kind === "plugin";
        const card = element("article", "", "profile-connection");
        card.dataset.packageKey = row.key;
        card.append(element("h4", row.title), element("p", row.description, "setting-note"));
        if (managed) {
          const names = row.skills.map(s => s.name).join("、");
          card.append(element("p", "插件管理 · " + names), button("管理插件", () => window.KagentSettings.open("plugins")));
          return card;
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
        if (!row.blocked) actions.append(toggle);
        if (confirmedDelete === row.key) {
          actions.append(button("确认卸载", () => run(async () => {
            await invoke("remove_skill_package", {key:row.key, expectedDigest:row.sha256});
            confirmedDelete = null; if (await load()) say("已卸载并移除各项目中的启用记录。");
          })), button("取消", () => { confirmedDelete = null; render(); }));
        } else {
          actions.append(button("卸载", () => { confirmedDelete = row.key; render(); }));
        }
        card.append(actions);
        return card;
      }));
      if (!relevant.length) list.append(element("p", "尚未安装" + (plugins ? "文本技能插件。" : "本机技能。"), "setting-note"));
    }
    async function load() {
      const path = project(), token = ++generation;
      if (path !== loadedProject) { rows = []; list.replaceChildren(); }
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
      if (!file.size || file.size > 2 * 1024 * 1024) throw Error("请选择不超过 2 MiB 的文件。");
      const bytes = Array.from(new Uint8Array(await file.arrayBuffer()));
      const result = await invoke("preview_skill_package", {source:file.name, bytes});
      const pkg = result.package;
      if (pkg.kind !== kind) throw Error(plugins ? "请在「技能」页导入独立技能。" : "请在「插件」页导入该插件。");
      draft = {result, bytes, source:file.name};
      say("");
      const confirm = button(result.previous_digest ? "确认替换已安装版本" : "确认安装", () => run(async () => {
        if (!draft) return;
        const {result,bytes,source} = draft;
        await invoke("install_skill_package", {source, bytes, expectedDigest:result.package.sha256, previousDigest:result.previous_digest});
        clearDraft(); if (await load()) say("安装完成。");
      }));
      const actions = element("div", "", "package-actions");
      actions.append(confirm, button("取消安装", clearDraft));
      preview.replaceChildren(element("h4", "预览 · " + pkg.title), element("p", pkg.description), details(pkg, true), actions);
      preview.hidden = false;
    });
    document.addEventListener("kagent:settings-tab", event => {
      if (event.detail === (plugins ? "plugins" : "skills")) { say(""); load(); }
    });
    const reloadVisible = () => {
      ++generation;
      if (!host.closest("section").hidden && document.getElementById("workspace-settings").open) load();
    };
    document.addEventListener("kagent:project-opened", reloadVisible);
    document.addEventListener("kagent:workspace-left", reloadVisible);
  }
  setup(document.getElementById("plugin-packages"), true);
  setup(document.getElementById("direct-skill-packages"), false);
})();
