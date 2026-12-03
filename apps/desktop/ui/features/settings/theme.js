"use strict";

// Both the project document and workspace apply the saved mode before painting.
(() => {
  const key = "kagent.preferences.settings-theme";
  const appearanceKey = "kagent.preferences.appearance.v1";
  const root = document.documentElement;
  const colors = ["--bg","--panel","--raised","--line","--text","--dim","--accent","--cyan","--amber"];
  const fonts = {
    ui: {
      default:["应用默认",""],
      system:["系统界面字体",'system-ui, "Microsoft YaHei UI", sans-serif'],
      yahei:["微软雅黑",'"Microsoft YaHei UI", "Microsoft YaHei", sans-serif'],
      song:["宋体",'"SimSun", "Songti SC", "Noto Serif CJK SC", serif']
    },
    mono: {
      default:["应用默认",""],
      cascadia:["Cascadia Mono",'"Cascadia Mono", Consolas, monospace'],
      consolas:["Consolas",'Consolas, "Cascadia Mono", monospace'],
      courier:["Courier New",'"Courier New", Courier, monospace']
    }
  };
  const system = matchMedia("(prefers-color-scheme: light)");
  let mode = "system";
  let appearance;
  function color(value) {
    if (typeof value !== "string" || value.length > 90) return null;
    const text = value.trim();
    if (!/^(?:#[\da-f]{3,8}|(?:rgb|rgba|hsl|hsla)\([\d.%+\-,\s/]+\)|[a-z]+)$/i.test(text) ||
        /^(?:inherit|initial|unset|revert|revertlayer|currentcolor)$/i.test(text) || !CSS.supports("color",text)) return null;
    return text;
  }
  function validated(raw) {
    const result = {ui:"default", mono:"default", palette:null};
    for (const kind of ["ui","mono"]) {
      if (typeof raw?.[kind] === "string" && Object.hasOwn(fonts[kind],raw[kind])) result[kind] = raw[kind];
    }
    const palette = raw?.palette;
    if (!palette || typeof palette.name !== "string" || !palette.name.trim()) return result;
    const normalized = {name:palette.name.slice(0,120)};
    let count = 0;
    for (const scope of ["base","light","dark"]) {
      normalized[scope] = {};
      for (const token of colors) {
        const value = color(palette[scope]?.[token]);
        if (value) { normalized[scope][token] = value; count++; }
      }
    }
    if (count) result.palette = normalized;
    return result;
  }
  function read() {
    try { return validated(JSON.parse(localStorage.getItem(appearanceKey))); }
    catch { return validated(null); }
  }
  function paint() {
    root.style.fontFamily = fonts.ui[appearance.ui][1];
    if (appearance.mono === "default") root.style.removeProperty("--mono");
    else root.style.setProperty("--mono", fonts.mono[appearance.mono][1]);
    const values = {...appearance.palette?.base,...appearance.palette?.[root.dataset.theme]};
    for (const key of colors) {
      root.toggleAttribute("data-custom-" + key.slice(2), Boolean(values[key]));
      if (values[key]) root.style.setProperty(key,values[key]); else root.style.removeProperty(key);
    }
  }
  function sync() {
    appearance = read();
    paint();
    window.dispatchEvent(new Event("kagent:appearance-updated"));
  }
  function save(patch) {
    const next = validated({...read(), ...patch});
    try { localStorage.setItem(appearanceKey, JSON.stringify(next)); }
    catch { throw Error("无法保存外观设置，请检查本机存储。"); }
    sync();
  }
  window.KagentAppearance = {fonts,colors,color,read,save};
  appearance = read();
  function apply(value) {
    mode = ["dark", "light", "system"].includes(value) ? value : "system";
    root.dataset.theme = mode === "system" ? (system.matches ? "light" : "dark") : mode;
    paint();
  }
  try { apply(localStorage.getItem(key)); } catch { apply("system"); }
  system.addEventListener("change", () => apply(mode));
  window.addEventListener("storage", event => {
    if (event.key === key || event.key === null) apply(event.newValue);
    if (event.key === appearanceKey || event.key === null) sync();
  });
  window.addEventListener("kagent:theme", event => apply(event.detail));
})();
