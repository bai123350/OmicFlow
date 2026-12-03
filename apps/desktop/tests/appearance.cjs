module.exports = async function checkAppearance() {
  const get = id => document.getElementById(id);
  const wait = async predicate => {
    for(let i=0;i<60;i++) { if(predicate()) return; await new Promise(resolve=>setTimeout(resolve,10)); }
    throw Error("appearance change timed out");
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
    change("appearance-ui","song"); change("appearance-mono","consolas");
    const root = document.documentElement, home = get("project-page").contentDocument.documentElement;
    check(getComputedStyle(get("chat-question")).fontFamily.includes("SimSun") &&
      getComputedStyle(document.querySelector(".settings-preview code")).fontFamily.includes("Consolas"),
      "font settings change the actual composer and monospace preview");
    await wait(() => home.style.fontFamily.includes("SimSun"));
    const initial = root.dataset.theme;
    change("settings-theme","dark");
    file("lab-theme.css",':root {--accent: #9850b0; --cyan: #55cc99} :root[data-theme="light"] { --accent: #334477; }');
    await wait(()=>get("appearance-file-name").textContent.includes("lab-theme.css"));
    check(root.style.getPropertyValue("--accent") === "#9850b0", "base palette overrides theme colors");
    change("settings-theme","light");
    check(root.style.getPropertyValue("--accent") === "#334477", "the light palette follows the selected mode");
    await wait(()=>home.style.getPropertyValue("--accent")==="#334477");
    for (const invalid of [':root {--accent:url(https://example.invalid/a)}','body {display:none}', '@import "https://example.invalid/style";']) {
      get("appearance-status").textContent="";
      file("rejected.css",invalid);
      await wait(()=>get("appearance-status").textContent.length>0);
      check(get("appearance-file-name").textContent.includes("lab-theme.css") && root.style.getPropertyValue("--accent")==="#334477",
        "invalid files leave the last confirmed palette intact");
    }
    const frame=get("project-page");
    const loaded=new Promise(resolve=>frame.addEventListener("load",resolve,{once:true}));
    frame.contentWindow.location.reload(); await loaded;
    check(frame.contentDocument.documentElement.style.fontFamily.includes("SimSun") &&
      frame.contentDocument.documentElement.style.getPropertyValue("--accent")==="#334477", "a fresh document restores fonts and palette from storage");
    get("appearance-clear").click();
    check(!root.style.getPropertyValue("--accent") && get("appearance-clear").disabled &&
      getComputedStyle(get("chat-question")).fontFamily.includes("SimSun"), "clearing the palette retains the user's font choice");
    change("settings-theme",initial);
    await fetch("/report",{method:"POST",body:"ok"});
  } catch(error) { await fetch("/report",{method:"POST",body:String(error.stack || error)}); }
};
