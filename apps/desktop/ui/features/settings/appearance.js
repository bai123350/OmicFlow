"use strict";
(() => {
  const api = window.KagentAppearance;
  const panel = document.getElementById("appearance-customization");
  document.querySelector(".settings-preview").setAttribute("aria-label","字体、字号与配色预览");
  panel.innerHTML = `
    <div class="settings-card"><h3>字体</h3>
      <div class="setting-row"><label for="appearance-ui">界面字体</label><select id="appearance-ui"></select></div>
      <div class="setting-row"><label for="appearance-mono">代码与终端字体</label><select id="appearance-mono"></select></div>
      <p class="setting-note">使用本机字体，缺少字形时采用系统后备字体。</p>
    </div>
    <div class="settings-card"><h3>自定义主题 CSS</h3>
      <p id="appearance-file-name"></p>
      <div class="appearance-actions"><button type="button" id="appearance-import">导入 CSS</button>
        <button type="button" id="appearance-clear">清除配色</button>
        <input type="file" id="appearance-file" accept=".css,text/css" hidden></div>
      <details><summary>主题文件格式</summary>
        <p>在 :root 中设置全局颜色，也可使用 :root[data-theme="light"] 和 :root[data-theme="dark"] 分别指定配色。</p>
        <code>:root { --accent: #8461bf; }</code><p class="appearance-tokens"></p>
      </details>
    </div><p id="appearance-status" role="status"></p>`;
  panel.querySelector(".appearance-tokens").textContent = "可用颜色变量：" + api.colors.join("、");
  const get = id => document.getElementById("appearance-" + id);
  for (const kind of ["ui","mono"]) {
    const select = get(kind);
    select.replaceChildren(...Object.entries(api.fonts[kind]).map(([key,[name]]) => new Option(name,key)));
    select.addEventListener("change", () => {
      try { api.save({[kind]:select.value}); get("status").textContent = "字体已保存。"; }
      catch (error) { render(); get("status").textContent = error.message; }
    });
  }
  function render() {
    const saved = api.read();
    get("ui").value = saved.ui;
    get("mono").value = saved.mono;
    get("file-name").textContent = saved.palette ? "当前主题 · " + saved.palette.name : "正在使用内置配色。";
    get("clear").disabled = !saved.palette;
  }
  function parse(text,name) {
    const palette = {name, base:{}, light:{}, dark:{}};
    let remaining = text.replace(/\/\*[\s\S]*?\*\//g,"").trim();
    let count = 0;
    while (remaining) {
      const rule = /^:root(?:\[\s*data-theme\s*=\s*(?:"(light|dark)"|'(light|dark)'|(light|dark))\s*\])?\s*\{([^{}]*)\}/.exec(remaining);
      if (!rule) throw Error("主题文件只支持 :root 和明暗主题的颜色变量规则。");
      const scope = rule[1] || rule[2] || rule[3] || "base";
      for (const declaration of rule[4].split(";").map(s => s.trim()).filter(Boolean)) {
        const part = /^(--[a-z-]+)\s*:\s*([\s\S]+)$/.exec(declaration);
        if (!part || !api.colors.includes(part[1])) throw Error("包含不支持的 CSS 属性，请查看主题文件格式。");
        const value = api.color(part[2]);
        if (!value) throw Error("颜色值无效 · " + part[1]);
        palette[scope][part[1]] = value;
        count++;
      }
      remaining = remaining.slice(rule[0].length).trimStart();
    }
    if (!count) throw Error("主题文件中没有可导入的颜色变量。");
    return palette;
  }
  let revision = 0;
  get("import").onclick = () => get("file").click();
  get("file").addEventListener("change", async () => {
    const file = get("file").files[0];
    if (!file) return;
    const current = ++revision;
    get("file").value = "";
    try {
      if (!/\.css$/i.test(file.name) || file.size > 64*1024) throw Error("请选择不超过 64 KiB 的 .css 文件。");
      const palette = parse(await file.text(),file.name);
      if (current !== revision) return;
      api.save({palette});
      get("status").textContent = "主题已应用。";
    } catch (error) {
      if (current === revision) get("status").textContent = error.message;
    }
  });
  get("clear").addEventListener("click", () => {
    revision++;
    try { api.save({palette:null}); get("status").textContent = "已恢复内置配色。"; }
    catch(error) { get("status").textContent = error.message; }
  });
  window.addEventListener("kagent:appearance-updated",render);
  render();
})();
