"use strict";

(() => {
  const tr = (zh,en) => window.KagentLocale.text(zh,en);
  const node = (tag,text = "",literal = false) => {
    const element = document.createElement(tag);
    element.textContent = text;
    if (literal) element.translate = false;
    return element;
  };
  const timestamp = seconds => new Date(seconds * 1000).toLocaleString();
  function panel(scope,recipe,runId,current) {
    const box = node("details");
    box.className = "package-panel";
    box.append(node("summary",runId
      ? tr("启动前的依赖快照","Pre-launch package snapshot")
      : tr("采集依赖与复现环境","Package versions and reconstruction")));
    const status = node("p");
    status.setAttribute("role","status");
    const body = node("div");
    box.append(status,body);
    const python = recipe.script.toLowerCase().endsWith(".py");
    const language = python ? "python" : "R";
    const source = recipe.root+"/.omicflow-packages/"+language;
    let busy = false, saved = null;
    const visible = () => current() && box.isConnected;
    const button = (action,label) => {
      const el = node("button",label);
      el.type = "button";
      el.className = "package-"+action;
      el.onclick = () => request(action);
      return el;
    };
    async function request(action) {
      if (busy || !visible()) return;
      const reviewed = action === "compare" || action === "rebuild";
      const approved = action === "rebuild" && body.querySelector("input")?.checked;
      if (action === "rebuild" && !approved) return;
      busy = true;
      status.classList.remove("experiment-error");
      status.textContent = tr("正在读取依赖信息…","Reading package information…");
      for (const item of body.querySelectorAll("button,input")) item.disabled = true;
      try {
        const result = await window.KagentNavigation.invoke("experiment_packages",{...scope,request:{
          action,...(runId ? {request_id:runId} : {expected_recipe:recipe}),
          ...(reviewed && {profile_id:saved.id}),approved
        }});
        if (!visible()) return;
        saved = result;
        status.textContent = "";
      } catch (error) {
        if (!visible()) return;
        status.classList.add("experiment-error");
        status.textContent = String(error);
      } finally {
        busy = false;
        if (visible()) render();
      }
    }
    function render() {
      body.replaceChildren();
      const controls = node("div");
      controls.className = "experiment-actions";
      if (!runId) controls.append(button("capture",tr("采集节点版本","Capture host versions")));
      if (saved) controls.append(button("compare",tr("与当前节点比较","Compare with host")));
      controls.append(button("load",tr("读取本地记录","Read local records")));
      body.append(controls);
      if (!saved) {
        body.append(node("p",runId
          ? tr("运行前未采集版本，无法补录。","No pre-launch snapshot was recorded.")
          : tr("尚未采集。采集后，后续使用相同配方的本会话实验会关联这次记录。",
            "No snapshot yet. Future runs in this chat with this recipe will reference your next capture.")));
        return;
      }
      const {manifest,sha256} = saved.profile;
      const entries = Object.entries(manifest.packages);
      body.append(node("p",tr("采集时间 ","Captured ")+timestamp(saved.saved)+" · "+language+" "+manifest.version+
        " · "+manifest.system+" "+manifest.machine,true),node("code","SHA-256 "+sha256,true),
        node("p",tr("清单仅记录可见的包版本，未验证运行时导入、系统库或包文件内容。",
          "This snapshot records visible package versions. Runtime imports, system libraries and package contents are unverified.")));
      const list = node("details");
      list.append(node("summary",tr("依赖版本","Package versions")+" ("+entries.length+")"),
        node("pre",entries.map(([name,value]) => name+" "+value).join("\n"),true));
      body.append(list);
      for (const [index,event] of saved.events.entries()) {
        const item = node("details");
        item.open = index === 0;
        const rebuild = event.action === "rebuild";
        const label = rebuild ? (event.directory ? tr("重建完成","Rebuilt")
          : tr("离线包版本不符，未重建","Local library differs. No environment created"))
          : tr("节点版本对比","Host comparison");
        item.append(node("summary",label+" · "+timestamp(event.saved)));
        if (event.directory) item.append(node("code",event.directory+"/bin/"+(python ? "python" : "Rscript"),true));
        if (event.changes.length) {
          item.append(node("pre",event.changes.map(c => c.name+" · "+(c.before??"—")+" → "+(c.after??"—")).join("\n"),true));
        } else item.append(node("p",tr("版本清单一致。","Version lists match.")));
        body.append(item);
      }
      body.append(node("p",tr("请在节点准备可信的已安装包目录，版本需和快照一致。重建只复制本地包，不联网、不启动脚本，也不切换实验解释器。",
        "Stage trusted installed packages matching the snapshot on the host. Reconstruction only copies local packages. It will not download, run your script or switch the experiment interpreter.")),
        node("code",source,true));
      const label = node("label",tr("同意在节点创建新的隔离环境","Create a new isolated environment on the host"));
      const agree = document.createElement("input");
      agree.type = "checkbox";
      label.prepend(agree);
      const rebuild = button("rebuild",tr("离线重建","Rebuild offline"));
      rebuild.disabled = true;
      agree.onchange = () => rebuild.disabled = !agree.checked;
      body.append(label,rebuild);
    }
    box.addEventListener("toggle",() => { if (box.open) request("load"); });
    return box;
  }
  window.KagentExperimentPackages = Object.freeze({panel});
})();
