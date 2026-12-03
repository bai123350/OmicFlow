"use strict";
(() => {
  const panel=document.getElementById("pet-settings-panel");
  const invoke=(name,args)=>window.__TAURI__.core.invoke(name,args);
  panel.innerHTML=`<div class="settings-card pet-card"><h3>像素小螈</h3>
    <p>桌面小窗会随当前对话显示待命、工作、完成或失败状态。</p>
    <form id="pet-form"><fieldset id="pet-fields" disabled>
      <label class="pet-toggle"><input type="checkbox" id="pet-enabled"> 显示桌面宠物</label>
      <div class="setting-row"><label for="pet-corner">屏幕位置</label><select id="pet-corner">
        <option value="bottom_right">右下角</option><option value="bottom_left">左下角</option>
        <option value="top_right">右上角</option><option value="top_left">左上角</option></select></div>
      <div class="setting-row"><label for="pet-size">宠物大小</label><select id="pet-size">
        <option value="small">小</option><option value="medium">中</option><option value="large">大</option></select></div>
      <button type="submit" class="settings-primary">保存设置</button></fieldset></form>
    <p id="pet-status" role="status"></p><button id="pet-retry" type="button" hidden>重新读取</button></div>`;
  const get=id=>document.getElementById("pet-"+id);
  let writing=false,revision=0;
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
      get("size").value=view.size;get("corner").value=view.corner;
      get("fields").disabled=false;
      get("status").textContent=view.error||(view.enabled?(view.visible?"桌面宠物已显示。":"桌面宠物当前未显示。"):"桌面宠物已关闭。");
    }catch(error){if(current===revision){get("status").textContent=String(error);get("fields").disabled=!settings;get("retry").hidden=false;}}
    finally{if(current===revision)writing=false;}
  }
  get("form").addEventListener("submit",e=>{
    e.preventDefault();
    update({enabled:get("enabled").checked,corner:get("corner").value,size:get("size").value});
  });
  get("retry").onclick=()=>update();
  document.addEventListener("kagent:settings-tab",e=>{if(e.detail==="pet")update();});
})();
