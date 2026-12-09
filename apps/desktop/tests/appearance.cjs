module.exports = async function checkAppearance() {
  const get = id => document.getElementById(id);
  const wait = async (predicate, message = "appearance change timed out") => {
    for (let i = 0; i < 120; i++) {
      if (predicate()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(message);
  };
  const check = (ok,message) => { if(!ok) throw Error(message); };
  const change = (id,value) => { const input = get(id); input.value=value; input.dispatchEvent(new Event("change",{bubbles:true})); };
  const file = (name,css) => {
    const data=new DataTransfer(); data.items.add(new File([css],name,{type:"text/css"}));
    const input=get("appearance-file"); input.files=data.files; input.dispatchEvent(new Event("change"));
  };
  try {
    await projectDocument();
    window.KagentSettings.open("appearance");
    const phaseKey = "fixture.appearance.phase";
    const storageKey = "kagent.preferences.settings-theme";
    const root = document.documentElement;
    const frame = get("project-page");
    const home = () => frame.contentDocument.documentElement;
    const group = get("settings-theme");
    const modes = ["light", "dark", "system"];
    const radios = [...document.querySelectorAll('input[type="radio"][name="settings-theme"]')];
    const radio = mode => get(`settings-theme-${mode}`);
    const card = mode => radio(mode).labels[0];
    check(group?.localName === "fieldset" && group.querySelector("legend")?.textContent.trim() === "界面主题" &&
      radios.length === 3 && modes.every((mode, index) => radios[index] === radio(mode) && group.contains(radio(mode)) &&
        radio(mode).value === mode && card(mode)?.textContent.trim()), "Appearance offers three directly labeled theme radio cards");
    const selected = mode => radios.filter(option => option.checked).length === 1 && radio(mode).checked;
    const runningMode = mode => root.dataset.theme === mode && home().dataset.theme === mode;
    const choose = mode => {
      const label = card(mode);
      label.scrollIntoView({block:"nearest"});
      const box = label.getBoundingClientRect();
      check(label.contains(document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2)),
        `the ${mode} card is visible and clickable at this window size`);
      label.click();
      check(selected(mode) && localStorage.getItem(storageKey) === mode, `the ${mode} card selects and stores exactly one mode`);
    };
    const report = () => fetch("/report", {method:"POST",body:"ok"});
    const phase = sessionStorage.getItem(phaseKey);
    if (phase === "legacy") {
      check(selected("dark") && runningMode("dark"), "an existing legacy preference string restores the matching card and both documents");
      await report();
      return;
    }
    if (phase === "reloaded") {
      check(selected("light") && runningMode("light") && home().style.fontFamily.includes("SimSun") &&
        home().style.getPropertyValue("--accent") === "#334477", "a fresh workspace restores the chosen card, fonts and palette from disk");
      get("appearance-clear").click();
      check(!root.style.getPropertyValue("--accent") && get("appearance-clear").disabled &&
        getComputedStyle(get("chat-question")).fontFamily.includes("SimSun"), "clearing the palette retains the user's font choice");
      localStorage.setItem(storageKey, "dark");
      sessionStorage.setItem(phaseKey, "legacy");
      location.reload();
      return;
    }

    const systemTheme = () => matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
    check(selected("system") && runningMode(systemTheme()) && !localStorage.getItem(storageKey),
      "a new profile follows the system before a user chooses a theme");
    const content = document.querySelector("#workspace-settings .settings-content");
    const limits = content.getBoundingClientRect();
    const boxes = modes.map(mode => card(mode).getBoundingClientRect());
    check(boxes.every(({left,right,width,height}) => left >= limits.left - 1 && right <= limits.right + 1 && width > 0 && height > 0) &&
      content.scrollWidth <= content.clientWidth + 1 && document.documentElement.scrollWidth <= innerWidth + 1,
      "all three cards fit the settings content without horizontal overflow");
    for (const option of radios) {
      option.focus();
      check(document.activeElement === option && option.tabIndex >= 0, `the ${option.value} theme radio can receive keyboard focus`);
    }

    choose("dark");
    await wait(() => runningMode("dark"), "the dark card applies to the chat and project home immediately");
    const darkChat = getComputedStyle(get("chat-dock")).backgroundColor;
    choose("light");
    await wait(() => runningMode("light") && getComputedStyle(get("chat-dock")).backgroundColor !== darkChat,
      "the light card updates the visible chat palette and project home");
    choose("system");
    await wait(() => runningMode(systemTheme()), "the system card applies the current system palette in both documents");

    change("appearance-ui","song"); change("appearance-mono","consolas");
    check(getComputedStyle(get("chat-question")).fontFamily.includes("SimSun") &&
      getComputedStyle(document.querySelector(".settings-preview code")).fontFamily.includes("Consolas"),
      "font settings change the actual composer and monospace preview");
    await wait(() => home().style.fontFamily.includes("SimSun"));
    choose("dark");
    file("lab-theme.css",':root {--accent: #9850b0; --cyan: #55cc99} :root[data-theme="light"] { --accent: #334477; }');
    await wait(()=>get("appearance-file-name").textContent.includes("lab-theme.css"));
    check(root.style.getPropertyValue("--accent") === "#9850b0", "base palette overrides theme colors");
    choose("light");
    check(root.style.getPropertyValue("--accent") === "#334477", "the light palette follows the selected mode");
    await wait(()=>home().style.getPropertyValue("--accent")==="#334477");
    for (const invalid of [':root {--accent:url(https://example.invalid/a)}','body {display:none}', '@import "https://example.invalid/style";']) {
      get("appearance-status").textContent="";
      file("rejected.css",invalid);
      await wait(()=>get("appearance-status").textContent.length>0);
      check(get("appearance-file-name").textContent.includes("lab-theme.css") && root.style.getPropertyValue("--accent")==="#334477",
        "invalid files leave the last confirmed palette intact");
    }
    const loaded=new Promise(resolve=>frame.addEventListener("load",resolve,{once:true}));
    frame.contentWindow.location.reload(); await loaded;
    check(home().dataset.theme === "light" && home().style.fontFamily.includes("SimSun") && home().style.getPropertyValue("--accent")==="#334477",
      "reloading only project home restores its mode, fonts and imported palette");
    get("settings-back").click();
    window.KagentSettings.open("appearance");
    check(selected("light"), "reopening Appearance keeps the persisted card selected");
    sessionStorage.setItem(phaseKey, "reloaded");
    location.reload();
  } catch(error) { await fetch("/report",{method:"POST",body:String(error.stack || error)}); }
};
