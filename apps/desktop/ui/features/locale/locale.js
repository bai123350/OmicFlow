"use strict";

(() => {
  const storageKey = "kagent.preferences.language";
  const defaultLanguage = "zh-CN";
  const root = document.documentElement;
  const english = new Map(Object.entries({...window.KagentStaticEnglish, ...window.KagentDynamicEnglish}));
  const patterns = window.KagentEnglishPatterns ?? [];
  const ignored = [
    "script", "style", "svg", "[contenteditable]", "[translate=no]", "[data-no-translate]",
    "#workspace-project-name", ".project-title", ".project-path", ".chat-body:not(.answer-content)", ".answer-prose", ".receipt-question",
    ".citation-title",
  ].join(",");
  const literalText = "textarea, pre, code";
  const attributes = ["title", "aria-label", "aria-description", "placeholder", "alt"];
  const textSources = new WeakMap();
  const attributeSources = new WeakMap();
  const normalize = value => value === "en" ? "en" : defaultLanguage;
  let language = defaultLanguage;
  let watching = false;
  try { language = normalize(localStorage.getItem(storageKey)); }
  catch { /* Chinese is available even when local storage is disabled. */ }
  root.lang = language;

  function text(source, translation) {
    if (language !== "en" || !source) return source;
    const label = source.trim();
    if (!label) return source;
    const known = translation ?? english.get(label);
    if (known !== undefined) return source.replace(label, () => known);
    if (!/\p{Script=Han}/u.test(label)) return source;
    for (const [pattern, replacement] of patterns) {
      const translated = label.replace(pattern, replacement);
      if (translated !== label) return source.replace(label, () => translated);
    }
    return source;
  }

  function updateText(node) {
    const parent = node.parentElement;
    if (parent.closest(literalText)) return;
    const previous = textSources.get(node);
    const source = previous?.translated === node.data ? previous.source : node.data;
    const explicit = parent.dataset.en;
    const translated = text(source, explicit);
    if (translated === source) textSources.delete(node);
    else textSources.set(node, {source, translated});
    if (translated === node.data) return;
    // A label-only option uses its current text as its submission value.
    if (parent.matches("option") && !parent.hasAttribute("value")) parent.value = parent.value;
    node.data = translated;
  }

  function updateAttributes(node) {
    for (const name of attributes) {
      if (name === "title" && node.closest(literalText)) continue;
      const value = node.getAttribute(name);
      const previous = attributeSources.get(node)?.get(name);
      if (value === null && !previous) continue;
      const source = previous?.translated === value ? previous.source : value;
      const translated = text(source, node.getAttribute(`data-en-${name}`) ?? undefined);
      if (translated !== source) {
        let sources = attributeSources.get(node);
        if (!sources) attributeSources.set(node, sources = new Map());
        sources.set(name, {source, translated});
      } else {
        attributeSources.get(node)?.delete(name);
      }
      if (translated !== value) node.setAttribute(name, translated);
    }
  }

  function translateTree(node) {
    if (node.nodeType === Node.TEXT_NODE) {
      if (node.parentElement && !node.parentElement.closest(ignored)) updateText(node);
      return;
    }
    if (node.nodeType !== Node.ELEMENT_NODE || node.closest(ignored)) return;
    updateAttributes(node);
    const walker = document.createTreeWalker(node, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, {
      acceptNode: child => child.nodeType === Node.ELEMENT_NODE && child.matches(ignored)
        ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT,
    });
    while (walker.nextNode()) {
      const child = walker.currentNode;
      if (child.nodeType === Node.TEXT_NODE) updateText(child);
      else updateAttributes(child);
    }
  }

  const observer = new MutationObserver(changes => {
    for (const change of changes) {
      if (change.type === "childList") {
        for (const node of change.addedNodes) if (node.isConnected) translateTree(node);
      } else if (change.target.isConnected) {
        if (change.type === "characterData") translateTree(change.target);
        else if (!change.target.closest(ignored)) updateAttributes(change.target);
      }
    }
  });

  function refresh() {
    observer.disconnect();
    translateTree(root);
    if (language === "en") observer.observe(root, {
      subtree:true, childList:true, characterData:true, attributes:true, attributeFilter:attributes,
    });
  }

  function apply(value) {
    const next = normalize(value);
    if (next === language) return;
    language = next;
    root.lang = next;
    if (watching) refresh();
    window.dispatchEvent(new CustomEvent("kagent:localechange", {detail:next}));
  }

  window.KagentLocale = {
    get language() { return language; },
    text,
    setLanguage(value) {
      const next = normalize(value);
      localStorage.setItem(storageKey, next);
      apply(next);
    },
  };
  window.addEventListener("storage", event => {
    if (event.key === storageKey || event.key === null) apply(event.newValue);
  });
  document.addEventListener("DOMContentLoaded", () => {
    watching = true;
    if (language === "en") refresh();
  });
})();
