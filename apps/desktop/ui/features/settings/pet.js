"use strict";
(() => {
  const panel=document.getElementById("pet-settings-panel");
  const invoke=(name,args)=>window.__TAURI__.core.invoke(name,args);
  panel.innerHTML=`<div class="settings-card pet-card"><h3>宠物外形与位置</h3>
    <p>桌面小窗会随当前对话显示待命、工作、完成或失败状态。</p>
    <form id="pet-form"><fieldset id="pet-fields" disabled>
      <label class="pet-toggle"><input type="checkbox" id="pet-enabled"> 显示桌面宠物</label>
      <div class="setting-row"><label for="pet-skin">宠物外形</label><select id="pet-skin"><option value="builtin">内置 · 像素小螈</option></select></div>
      <button type="button" id="pet-import">导入 V2 宠物目录</button>
      <input type="file" id="pet-folder" webkitdirectory multiple hidden>
      <p class="setting-note">选择包含 pet.json 和 1536×2288 PNG 或 WebP 图集的目录。每次导入替换上次导入的外形。</p>
      <div class="setting-row"><label for="pet-corner">屏幕位置</label><select id="pet-corner">
        <option value="bottom_right">右下角</option><option value="bottom_left">左下角</option>
        <option value="top_right">右上角</option><option value="top_left">左上角</option></select></div>
      <div class="setting-row"><label for="pet-size">宠物大小</label><select id="pet-size">
        <option value="small">小</option><option value="medium">中</option><option value="large">大</option></select></div>
      <button type="submit" class="settings-primary">保存设置</button></fieldset></form>
    <p id="pet-status" role="status"></p><button id="pet-retry" type="button" hidden>重新读取</button></div>`;
  const get=id=>document.getElementById("pet-"+id);
  let writing=false,revision=0,activeSkin="builtin";
  async function update(settings) {
    if(writing)return;
    const current=++revision;
    writing=Boolean(settings);
    get("fields").disabled=true;
    get("status").textContent=settings?"正在保存…":"正在读取…";
    get("retry").hidden=true;
    try{
      const view=await(settings?invoke("save_pet_settings",{settings}):invoke("get_pet_settings"));
      if(current!==revision)return;
      get("enabled").checked=view.enabled;
      get("skin").replaceChildren(new Option("内置 · 像素小螈","builtin"));
      if(view.atlas_name)get("skin").add(new Option(view.atlas_name,"imported"));
      activeSkin=view.atlas_name && view.skin==="imported"?"imported":"builtin";
      get("skin").value=activeSkin;
      get("size").value=view.size;get("corner").value=view.corner;
      get("fields").disabled=false;
      get("status").textContent=view.error||(view.enabled?(view.visible?"桌面宠物已显示。":"桌面宠物当前未显示。"):"桌面宠物已关闭。");
    }catch(error){if(current===revision){get("status").textContent=String(error);get("fields").disabled=!settings;get("retry").hidden=false;}}
    finally{if(current===revision)writing=false;}
  }
  get("form").addEventListener("submit",e=>{
    e.preventDefault();
    update({enabled:get("enabled").checked,corner:get("corner").value,size:get("size").value,skin:get("skin").value});
  });
  get("import").onclick=()=>get("folder").click();
  get("folder").addEventListener("change",async()=>{
    const files=get("folder").files;
    if(writing || !files.length)return;
    writing=true;get("fields").disabled=true;get("status").textContent="正在验证并导入图集…";
    try{
      const {readPetFolder}=await import("./pet-atlas.js");
      const name=await invoke("import_pet_atlas",await readPetFolder(files));
      get("skin").replaceChildren(new Option("内置 · 像素小螈","builtin"),new Option(name,"imported"));
      get("skin").value="imported";
      get("status").textContent=activeSkin==="imported"?"已替换当前宠物的图集。":"图集已导入。保存设置后使用此外形。";
    }catch(error){get("status").textContent=String(error.message||error);}
    finally{get("folder").value="";get("fields").disabled=false;writing=false;}
  });
  get("retry").onclick=()=>update();
  document.addEventListener("kagent:settings-tab",e=>{if(e.detail==="pet")update();});
})();
