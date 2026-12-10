"use strict";

(() => {
  const get = id => document.getElementById(id);
  const dialog = get("workspace-settings");
  const opener = document.querySelector('[data-library="settings"]');
  const invoke = (command, args) => window.__TAURI__.core.invoke(command, args);
  const tabButtons = [...dialog.querySelectorAll("[data-settings-tab]")];
  const content = dialog.querySelector(".settings-content");
  const search = get("settings-search");
  const resultsPage = get("settings-search-page");
  const categories = dialog.querySelector(".settings-rail nav");
  const sections = [...dialog.querySelectorAll("[data-settings-section]")];
  const languageControl = get("settings-language");
  const root = document.documentElement;
  const providerSelect = get("settings-provider");
  const modelInput = get("settings-model-id");
  const endpointInput = get("settings-endpoint");
  const keyInput = get("settings-key");
  let currentTab = "general";
  let catalog;
  let editingProfile = null;
  let catalogRequest = 0;
  let loadingProviders = false;
  let retryDiscovery = false;
  let keyRequest = 0;
  let busy = false;
  let keyStatus;

  languageControl.value = window.KagentLocale.language;
  languageControl.addEventListener("change", () => {
    const notice = get("settings-language-status");
    try {
      window.KagentLocale.setLanguage(languageControl.value);
      notice.hidden = true;
    } catch {
      languageControl.value = window.KagentLocale.language;
      notice.hidden = false;
    }
  });

  function message(id, text) {
    get(id).textContent = text;
    get(id).hidden = !text;
  }
  function feedback(text, error = false) {
    get("settings-model-feedback").dataset.error = String(error);
    message("settings-model-feedback", text);
  }

  function savePreference(key, value) {
    try {
      localStorage.setItem(key, value);
      message("settings-preference-error", "");
    } catch {
      message("settings-preference-error", "设置已应用到当前窗口，保存到本机失败。");
    }
  }

  const themeSetting = get("settings-theme");
  const themeKey = "kagent.preferences.settings-theme";
  function selectTheme(value) {
    const choice = [...themeSetting.elements].find(radio => radio.value === value) ?? get("settings-theme-system");
    choice.checked = true;
  }
  try { selectTheme(localStorage.getItem(themeKey)); } catch { selectTheme("system"); }
  themeSetting.addEventListener("change", ({target:radio}) => {
    if (!radio.checked) return;
    window.dispatchEvent(new CustomEvent("kagent:theme", {detail:radio.value}));
    get("project-page").contentWindow?.dispatchEvent(new CustomEvent("kagent:theme", {detail:radio.value}));
    savePreference(themeKey, radio.value);
  });
  window.addEventListener("storage", event => {
    if (event.key === themeKey || event.key === null) selectTheme(event.newValue);
  });

  function applyPreferences() {
    const sendKey = get("settings-send-key").value;
    root.dataset.sendKey = sendKey;
    get("composer-hint").textContent = sendKey === "enter" ? "Shift + Enter 换行" : "Ctrl + Enter 发送";
    get("chat-send").title = sendKey === "enter" ? "发送消息（Enter）" : "发送消息（Ctrl + Enter）";
    root.style.setProperty("--settings-chat-size", get("settings-chat-size").value + "px");
    const terminalSize = get("settings-terminal-size").value;
    if (terminalSize === "auto") {
      delete root.dataset.terminalSize;
      root.style.removeProperty("--settings-terminal-size");
    } else {
      root.dataset.terminalSize = terminalSize;
      root.style.setProperty("--settings-terminal-size", terminalSize + "px");
    }
  }
  for (const id of ["settings-send-key", "settings-chat-size", "settings-terminal-size"]) {
    const control = get(id);
    const storageKey = `kagent.preferences.${id}`;
    try {
      const value = localStorage.getItem(storageKey);
      if ([...control.options].some(option => option.value === value)) control.value = value;
    } catch { /* The current window can still apply preferences. */ }
    control.addEventListener("change", () => {
      applyPreferences();
      savePreference(storageKey, control.value);
    });
  }
  applyPreferences();

  function provider() {
    return catalog?.providers.find(entry => entry.id === providerSelect.value);
  }
  function updateControls() {
    const editingDisabled = busy || loadingProviders;
    providerSelect.disabled = editingDisabled || !catalog?.providers?.length;
    get("settings-add-model").disabled = editingDisabled || !provider() || window.KagentModels.saving;
    get("settings-refresh-models").disabled = editingDisabled || window.KagentModels.saving;
    const profilesDisabled = editingDisabled || !catalog || window.KagentModels.saving;
    get("settings-new-profile").disabled = get("settings-cancel-edit").disabled = profilesDisabled;
    for (const action of get("settings-profiles").querySelectorAll("button")) {
      action.disabled = profilesDisabled || action.dataset.available === "false";
    }
    modelInput.disabled = endpointInput.disabled = editingDisabled;
    keyInput.disabled = get("settings-save-key").disabled = editingDisabled || !keyStatus?.supported;
    get("settings-remove-key").disabled = editingDisabled || !keyStatus?.stored;
    get("library-model").disabled = get("chat-model-toggle").disabled;
  }
  function credentialsDescription(entry) {
    if (entry.custom_endpoint) return "此地址可单独保存密钥，免鉴权服务可以留空。";
    if (!entry.key_env) return "此服务无需配置密钥。";
    return `环境变量 ${entry.key_env} · ${entry.has_key ? "已检测到凭据" : "尚未检测到凭据"}`;
  }
  function keyTarget(entry) {
    if (!entry.custom_endpoint) return {provider:entry.id};
    const baseUrl = endpointInput.value.trim();
    try {
      const url = new URL(baseUrl);
      if (!["https:", "http:"].includes(url.protocol) || url.username || url.password || url.search || url.hash) return null;
      return {provider:entry.id, baseUrl};
    } catch { return null; }
  }
  async function readKeyStatus(entry) {
    document.dispatchEvent(new CustomEvent("kagent:model-api-address", {detail:{
      provider:entry.id, baseUrl:entry.custom_endpoint ? endpointInput.value.trim() : null,
    }}));
    const request = ++keyRequest;
    keyStatus = null;
    get("settings-key-entry").hidden = get("settings-remove-key").hidden = true;
    const hint = get("settings-key-status");
    hint.textContent = credentialsDescription(entry);
    updateControls();
    const target = keyTarget(entry);
    if (!target) {
      hint.textContent = "填写基础 URL 后可设置此地址的密钥。";
      return;
    }
    try {
      const result = await invoke("model_key_status", target);
      if (request !== keyRequest) return;
      keyStatus = result;
      get("settings-key-entry").hidden = !result.supported;
      get("settings-remove-key").hidden = !result.stored;
      if (result.supported) {
        hint.textContent = result.stored ? "Windows 凭据管理器中已保存密钥。" : entry.custom_endpoint ? credentialsDescription(entry) :
          `${credentialsDescription(entry)}。也可以将密钥保存到 Windows 凭据管理器。`;
      }
    } catch {
      if (request !== keyRequest) return;
      hint.textContent = entry.custom_endpoint ? "请检查基础 URL，确认后可读取此地址的凭据状态。" :
        credentialsDescription(entry) + " · 无法读取系统凭据状态";
    }
    updateControls();
  }

  function showProvider(preserveInput = false) {
    const entry = provider();
    get("settings-provider-details").hidden = !entry;
    if (!entry) return;
    get("settings-url-field").hidden = !entry.custom_endpoint;
    endpointInput.required = entry.custom_endpoint;
    const chosen = catalog.selected?.provider === entry.id ? catalog.selected : null;
    const suggestions = catalog.options.filter(option => option.provider === entry.id);
    if (!preserveInput) {
      modelInput.value = chosen?.model || "";
      endpointInput.value = chosen?.base_url || entry.base_url || "";
    }
    get("settings-fixed-endpoint").textContent = entry.custom_endpoint
      ? "填写自托管服务器的兼容 API 地址。回环地址可用于到远端服务器的 SSH 转发。"
      : entry.base_url;
    const endpoints = new Set(suggestions.map(option => option.base_url).filter(Boolean));
    get("settings-saved-endpoints").replaceChildren(...[...endpoints].map(url => new Option(url, url)));
    showModelSuggestions(entry);
    readKeyStatus(entry);
  }
  function showModelSuggestions(entry) {
    const address = stripTrailingSlash(endpointInput.value.trim());
    const models = catalog.options.filter(option => option.provider === entry.id &&
      (!entry.custom_endpoint || !address || stripTrailingSlash(option.base_url || "") === address));
    const ids = new Set(models.map(option => option.model).filter(Boolean));
    get("settings-suggested-models").replaceChildren(...[...ids].map(id => new Option(id, id)));
  }
  function stripTrailingSlash(url) { return url.replace(/\/+$/, ""); }

  function sameProfile(a, b) {
    return a?.provider === b?.provider && a?.model === b?.model && a?.base_url === b?.base_url;
  }
  function editProfile(profile, focus = true) {
    editingProfile = profile;
    const title = get("settings-profile-editor-title");
    title.textContent = profile ? "编辑模型 · " + profile.model : "添加 API 接入";
    get("settings-cancel-edit").hidden = !profile;
    get("settings-add-model").textContent = profile ? "保存更改并使用" : "保存并使用模型";
    keyInput.value = "";
    feedback("");
    if (profile) providerSelect.value = profile.provider;
    const entry = provider();
    modelInput.value = profile?.model || "";
    endpointInput.value = profile?.base_url || entry?.base_url || "";
    showProvider(true);
    if (focus) {
      title.scrollIntoView({block:"start"});
      (profile ? modelInput : providerSelect).focus({preventScroll:true});
    }
  }
  function renderProfiles() {
    const list = get("settings-profiles");
    list.replaceChildren();
    const selected = catalog?.selected;
    const connection = profile => catalog.providers.find(p => p.id === profile.provider);
    get("settings-active-profile").textContent = selected
      ? selected.provider === "local" ? "本地模式" :
        [selected.model, connection(selected)?.label || selected.provider, selected.base_url || connection(selected)?.base_url].filter(Boolean).join(" · ")
      : catalog ? "尚无可用模型" : "未取得模型配置";
    if (!catalog) return;
    const groups = new Map();
    for (const profile of catalog.saved_profiles || []) {
      const entry = connection(profile);
      if (!entry) continue;
      const address = profile.base_url || entry.base_url || "";
      const key = JSON.stringify([profile.provider, address]);
      let group = groups.get(key);
      if (!group) {
        group = document.createElement("article");
        group.className = "profile-connection";
        const heading = document.createElement("h4");
        heading.textContent = entry.label;
        const url = document.createElement("p");
        url.className = "settings-path";
        url.textContent = address;
        group.append(heading, url);
        list.append(group);
        groups.set(key, group);
      }
      const row = document.createElement("div");
      row.className = "profile-model";
      const name = document.createElement("span");
      name.textContent = profile.model;
      const active = sameProfile(profile, selected);
      const available = catalog.options.some(item => sameProfile(item, profile));
      const use = document.createElement("button");
      use.type = "button";
      use.textContent = active ? "当前使用" : available ? "使用" : "暂不可用";
      use.dataset.available = String(available && !active);
      use.setAttribute("aria-label", use.textContent + " · " + profile.model);
      use.addEventListener("click", () => saveSelection(profile, true));
      const edit = document.createElement("button");
      edit.type = "button";
      edit.textContent = "编辑";
      edit.setAttribute("aria-label", "编辑 · " + profile.model);
      edit.addEventListener("click", () => editProfile(profile));
      const defaultButton = document.createElement("button");
      defaultButton.type = "button";
      const isDefault = sameProfile(catalog.default_profile, profile);
      defaultButton.textContent = isDefault ? "新会话默认" : "设为默认";
      defaultButton.dataset.available = String(available && !isDefault);
      defaultButton.setAttribute("aria-label", `${defaultButton.textContent} · ${profile.model}`);
      defaultButton.addEventListener("click", () => setDefault(profile));
      const actions = document.createElement("div");
      actions.className = "profile-model-actions";
      actions.append(use, edit, defaultButton);
      row.append(name, actions);
      group.append(row);
    }
    if (!groups.size) {
      const empty = document.createElement("p");
      empty.className = "setting-note";
      empty.textContent = "尚未保存模型配置。";
      list.append(empty);
    }
  }
  async function setDefault(profile) {
    if (busy || !catalog) return;
    busy = true;
    updateControls();
    try {
      catalog.default_profile = await invoke("chat_set_default_model", {selection:profile});
      renderProfiles();
      feedback(`新建会话默认使用 ${profile.model}。`);
    } catch (error) {
      feedback(`保存默认模型失败 · ${error}`, true);
    } finally {
      busy = false;
      updateControls();
    }
  }
  get("settings-new-profile").addEventListener("click", () => editProfile(null));
  get("settings-cancel-edit").addEventListener("click", () => editProfile(null));

  async function loadProviders(preserveInput = false, refresh = false) {
    const request = ++catalogRequest;
    const previous = providerSelect.value;
    loadingProviders = true;
    updateControls();
    message("settings-catalog-error", "");
    message("settings-discovery-status", refresh ? "正在向已配置的服务查询模型目录…" : "");
    get("settings-retry").hidden = true;
    try {
      const result = await invoke("chat_model_catalog", {refresh});
      if (refresh) document.dispatchEvent(new Event("kagent:model-directory-refreshed"));
      if (request !== catalogRequest) return;
      if (!result.providers?.length) throw Error("服务商列表为空。");
      catalog = result;
      renderProfiles();
      providerSelect.replaceChildren(...catalog.providers.map(entry => new Option(entry.label, entry.id)));
      const preferred = [previous, catalog.selected?.provider, "openai"].find(id => catalog.providers.some(p => p.id === id));
      if (preferred) providerSelect.value = preferred;
      if (!preserveInput && editingProfile) editProfile(null, false);
      showProvider(preserveInput && previous === providerSelect.value);
      if (refresh) {
        const count = catalog.options.filter(option => option.model).length;
        message("settings-discovery-status", `目录已刷新，当前有 ${count} 个可选模型。`);
      }
      message("settings-catalog-error", (catalog.notices || []).join(" · "));
    } catch (err) {
      if (request !== catalogRequest) return;
      if (!preserveInput) {
        catalog = null;
        renderProfiles();
        providerSelect.replaceChildren();
        get("settings-provider-details").hidden = true;
      }
      retryDiscovery = refresh;
      message("settings-discovery-status", "");
      message("settings-catalog-error", `${refresh ? "刷新模型目录" : "读取服务商"}失败 · ${err}`);
      get("settings-retry").hidden = false;
    }
    loadingProviders = false;
    updateControls();
  }
  providerSelect.addEventListener("change", () => {
    keyInput.value = "";
    feedback("");
    showProvider();
  });
  endpointInput.addEventListener("input", () => {
    keyInput.value = "";
    feedback("");
    const entry = provider();
    if (entry?.custom_endpoint) {
      showModelSuggestions(entry);
      readKeyStatus(entry);
    }
  });
  get("settings-retry").addEventListener("click", () => loadProviders(Boolean(catalog), retryDiscovery));
  get("settings-refresh-models").addEventListener("click", () => loadProviders(true, true));
  document.addEventListener("kagent:model-saving", updateControls);
  async function changeKey(remove) {
    if (busy || loadingProviders || !keyStatus?.supported) return;
    const target = keyTarget(provider());
    if (!target) return;
    busy = true;
    updateControls();
    try {
      if (remove) await invoke("model_remove_key", target);
      else await invoke("model_save_key", {...target, key:keyInput.value.trim()});
      keyInput.value = "";
      document.dispatchEvent(new Event("kagent:model-credentials-changed"));
      if (dialog.open && currentTab === "models") {
        await loadProviders(true);
        feedback(remove ? "已移除保存的密钥。" : "密钥已保存到 Windows 凭据管理器。");
      }
    } catch {
      feedback(remove ? "移除失败，请重试。" : "保存失败，请检查密钥并重试。", true);
    } finally {
      busy = false;
      updateControls();
    }
  }
  get("settings-key-form").addEventListener("submit", event => { event.preventDefault(); changeKey(false); });
  get("settings-remove-key").addEventListener("click", () => changeKey(true));
  get("settings-model-form").addEventListener("submit", async event => {
    event.preventDefault();
    const entry = provider();
    if (busy || loadingProviders || !entry || window.KagentModels.saving) return;
    const selection = {provider:entry.id, model:modelInput.value.trim()};
    if (entry.custom_endpoint) selection.base_url = endpointInput.value.trim();
    await saveSelection(selection, false);
  });
  async function saveSelection(selection, existing) {
    if (busy || loadingProviders || window.KagentModels.saving) return;
    busy = true;
    updateControls();
    try {
      const active = existing
        ? await window.KagentModels.select(selection)
        : await window.KagentModels.configure(selection, editingProfile);
      if (dialog.open && currentTab === "models") {
        if (!existing && editingProfile) editProfile(null, false);
        await loadProviders(true);
        feedback(`新提交的任务将使用 ${active.model}。`);
      }
    } catch (err) {
      feedback(`保存模型失败 · ${err}`, true);
    } finally {
      busy = false;
      updateControls();
    }
  }

  function displayTab(tab) {
    for (const item of tabButtons) {
      if (item.dataset.settingsTab === tab) item.setAttribute("aria-current", "page");
      else item.removeAttribute("aria-current");
    }
    for (const section of sections) {
      section.hidden = section.dataset.settingsSection !== tab;
    }
    content.scrollTop = 0;
  }
  function showTab(tab) {
    keyInput.value = "";
    feedback("");
    currentTab = tab;
    search.value = "";
    resultsPage.hidden = true;
    categories.hidden = false;
    displayTab(tab);
    document.dispatchEvent(new CustomEvent("kagent:settings-tab", {detail:tab}));
    if (tab === "models") loadProviders();
    if (tab === "general") {
      const project = history.state?.project;
      get("settings-current-model").textContent = get("chat-model-name").textContent;
      get("settings-project-name").toggleAttribute("data-no-translate", Boolean(project?.name));
      get("settings-project-path").toggleAttribute("data-no-translate", Boolean(project?.path));
      get("settings-project-name").textContent = project?.name || "当前项目";
      get("settings-project-path").textContent = project?.path || "尚未选择项目目录";
      updateControls();
    }
  }
  function open(tab = "general") {
    showTab(tab);
    if (!dialog.open) dialog.showModal();
    opener.setAttribute("aria-expanded", "true");
    tabButtons.find(button => button.dataset.settingsTab === tab).focus({preventScroll:true});
  }
  function openRunBudget() {
    open("agent");
    const scope = get("agent-scope");
    const target = history.state?.project?.path ? "project" : "application";
    if (scope.value !== target) {
      scope.value = target;
      scope.dispatchEvent(new Event("change"));
    }
  }
  window.KagentSettings = {open, openRunBudget};
  new MutationObserver(() => {
    if (dialog.open) {
      updateControls();
      get("settings-current-model").textContent = get("chat-model-name").textContent;
    }
  }).observe(get("chat-model-toggle"), {attributes:true, attributeFilter:["disabled", "aria-label"]});
  for (const button of tabButtons) button.addEventListener("click", () => showTab(button.dataset.settingsTab));
  for (const link of dialog.querySelectorAll("[data-settings-open]")) {
    link.addEventListener("click", () => open(link.dataset.settingsOpen));
  }

  function* searchEntries() {
    for (const section of sections) {
      const tab = section.dataset.settingsSection;
      const heading = section.querySelector("h2");
      const category = heading.textContent;
      const route = tabButtons.find(button => button.dataset.settingsTab === tab);
      const group = route?.closest('[role="group"]')?.querySelector("h3")?.textContent || "";
      yield {tab, category, title:category, target:heading,
        text:[section.dataset.searchTerms, route?.textContent, route?.dataset.aliases, group].join(" ")};
      for (const label of section.querySelectorAll("label[for]")) {
        const control = get(label.htmlFor);
        if (!control) continue;
        const title = (label.querySelector("strong") || label).textContent.trim();
        const selectOptions = control.tagName === "SELECT" ? control.textContent : "";
        const description = control.getAttribute("aria-describedby")?.split(/\s+/).map(id => get(id)?.textContent || "").join(" ")
          || label.closest(".setting-row")?.querySelector("p")?.textContent || "";
        yield {tab, category, title, target:control, text:description + " " + selectOptions};
      }
      for (const control of section.querySelectorAll("input[aria-label]")) {
        yield {tab, category, title:control.getAttribute("aria-label"), target:control, text:""};
      }
    }
  }
  function renderSearch() {
    const query = search.value.trim().toLocaleLowerCase();
    categories.hidden = Boolean(query);
    if (!query) {
      resultsPage.hidden = true;
      return;
    }
    resultsPage.hidden = false;
    const results = get("settings-search-results");
    results.replaceChildren();
    const words = query.split(/\s+/);
    for (const entry of searchEntries()) {
      const haystack = [entry.title, entry.category, entry.text].join(" ").toLocaleLowerCase();
      if (!words.every(word => haystack.includes(word))) continue;
      const button = document.createElement("button");
      button.type = "button";
      button.dataset.resultTab = entry.tab;
      const title = document.createElement("strong");
      title.textContent = entry.title;
      button.append(title);
      if (entry.title !== entry.category) {
        const category = document.createElement("small");
        category.textContent = entry.category;
        button.append(category);
      }
      button.addEventListener("click", () => {
        showTab(entry.tab);
        const heading = entry.target.closest("section").querySelector("h2");
        heading.tabIndex = -1;
        if (entry.target.matches(":disabled") || !entry.target.getClientRects().length) heading.focus();
        else entry.target.focus({preventScroll:true});
        (entry.target.getClientRects().length ? entry.target : heading).scrollIntoView({block:"nearest"});
      });
      results.append(button);
    }
    get("settings-search-count").textContent = results.childElementCount ? `找到 ${results.childElementCount} 项设置。` : "未找到匹配项，可尝试其他关键词。";
  }
  window.addEventListener("kagent:localechange", () => {
    languageControl.value = window.KagentLocale.language;
    if (dialog.open && currentTab === "general") {
      get("settings-current-model").textContent = get("chat-model-name").textContent;
    }
    if (search.value) renderSearch();
  });
  search.addEventListener("input", renderSearch);
  search.addEventListener("keydown", event => {
    if (event.isComposing) return;
    if (event.key === "Escape" && search.value) {
      event.preventDefault();
      search.value = "";
      renderSearch();
    }
    if (event.key === "Enter" && search.value.trim()) {
      event.preventDefault();
      get("settings-search-results").querySelector("button")?.click();
    }
    if (event.key === "ArrowDown" && !resultsPage.hidden) {
      event.preventDefault();
      get("settings-search-results").querySelector("button")?.focus();
    }
  });
  opener.addEventListener("click", () => open());
  get("settings-back").addEventListener("click", () => dialog.close());
  document.addEventListener("kagent:workspace-left", () => { if (dialog.open) dialog.close(); });
  dialog.addEventListener("close", () => {
    keyInput.value = "";
    loadingProviders = false;
    catalogRequest++;
    keyRequest++;
    opener.setAttribute("aria-expanded", "false");
  });
  document.addEventListener("keydown", event => {
    if (event.ctrlKey && event.key === "," && !event.repeat && !event.isComposing &&
        document.body.dataset.view === "workspace" && !document.querySelector("dialog[open]")) {
      event.preventDefault();
      open();
    }
  });
  function returnToWorkspace() {
    dialog.close();
    if (document.body.dataset.view === "home") window.KagentNavigation.openWorkspace();
  }
  get("library-model").addEventListener("click", () => {
    returnToWorkspace();
    const toggle = get("chat-model-toggle");
    toggle.focus();
    if (toggle.getAttribute("aria-expanded") !== "true") toggle.click();
  });
})();
