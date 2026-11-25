"use strict";

// Both the project document and workspace apply the saved mode before painting.
(() => {
  const key = "kagent.preferences.settings-theme";
  const system = matchMedia("(prefers-color-scheme: light)");
  let mode = "dark";
  function apply(value) {
    mode = ["dark", "light", "system"].includes(value) ? value : "dark";
    document.documentElement.dataset.theme = mode === "system" ? (system.matches ? "light" : "dark") : mode;
  }
  try { apply(localStorage.getItem(key)); } catch { apply("dark"); }
  system.addEventListener("change", () => apply(mode));
  window.addEventListener("storage", event => { if (event.key === key || event.key === null) apply(event.newValue); });
  window.addEventListener("kagent:theme", event => apply(event.detail));
})();
