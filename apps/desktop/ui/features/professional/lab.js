"use strict";

(() => {
  const pages = new Map();
  const dialog = document.getElementById("professional-lab");
  const opener = document.getElementById("open-professional");
  const tabs = document.getElementById("lab-pages");
  const project = document.getElementById("lab-project");
  const content = document.getElementById("lab-content");
  const tr = (zh,en) => window.KagentLocale.text(zh,en);
  let scope, controller, current, canLeave;

  function unmount() {
    controller?.abort();
    controller = current = canLeave = null;
    content.replaceChildren();
  }
  function close(force = false) {
    if (!force && canLeave && !canLeave()) return;
    unmount();
    project.textContent = "";
    tabs.replaceChildren();
    dialog.close();
  }
  function update({projectPath,sessionId,turns}) {
    const ready = Boolean(projectPath && Number.isSafeInteger(sessionId) && sessionId > 0);
    if (!ready || scope?.projectPath !== projectPath || scope.sessionId !== sessionId) close(true);
    scope = ready ? {projectPath,sessionId,turns} : null;
    opener.hidden = !scope || !pages.size;
  }
  function open(id = pages.keys().next().value, options = {}) {
    if (!scope || !pages.has(id) || current === id || (canLeave && !canLeave())) return;
    unmount();
    current = id;
    controller = new AbortController();
    const signal = controller.signal;
    const active = () => !signal.aborted && dialog.open;
    const root = document.createElement("section");
    root.className = "lab-page";
    root.dataset.page = id;
    root.setAttribute("aria-label",tr(...pages.get(id).title));
    content.append(root);
    project.textContent = scope.projectPath;
    if (!dialog.open) {
      for (const [key,page] of pages) {
        const tab = document.createElement("button");
        tab.type = "button";
        tab.dataset.labPage = key;
        tab.textContent = tr(...page.title);
        tab.onclick = () => open(key);
        tabs.append(tab);
      }
      dialog.showModal();
    }
    for (const tab of tabs.children) {
      tab.setAttribute("aria-pressed",String(tab.dataset.labPage === id));
      if (tab.dataset.labPage === id) tab.scrollIntoView({block:"nearest",inline:"nearest"});
    }
    content.scrollTop = 0;
    const ctx = {...scope, signal, active, tr, options,
      beforeLeave(fn) { if (active()) canLeave = fn; },
      invoke(command,args) {
        if (!active()) return Promise.reject(new Error(tr("当前页面已关闭。","Page closed.")));
        return window.KagentNavigation.invoke(command,args);
      },
    };
    function report(error) {
      if (!active()) return;
      const note = document.createElement("p");
      note.className = "lab-error";
      note.textContent = String(error);
      root.append(note);
    }
    try { Promise.resolve(pages.get(id).mount(root,ctx)).catch(report); }
    catch (error) { report(error); }
  }
  dialog.addEventListener("cancel", event => {event.preventDefault(); close();});
  dialog.addEventListener("close", () => {if (!dialog.open) unmount();});
  document.getElementById("lab-close").onclick = () => close();
  opener.onclick = () => open();
  window.OmicFlowLab = {
    register(page) {pages.set(page.id,page); if (scope) opener.hidden=false;},
    has(id) {return pages.has(id);},
    update, open,
  };
})();
