module.exports=async function checkPetSettings(){
  const get=id=>document.getElementById("pet-"+id);
  const tick=()=>new Promise(r=>setTimeout(r,0));
  const check=(ok,message)=>{if(!ok)throw Error(message);};
  const original=window.__TAURI__.core.invoke;
  let saved={enabled:false,corner:"bottom_right",size:"medium"},fail=false;
  window.__TAURI__.core.invoke=async(name,args)=>{
    if(name==="get_pet_settings")return {...saved,visible:saved.enabled};
    if(name==="save_pet_settings"){
      if(fail)throw Error("无法定位桌面宠物");
      saved=structuredClone(args.settings);return {...saved,visible:saved.enabled};
    }
    return original(name,args);
  };
  try{
    window.KagentSettings.open("pet");await tick();
    check(!get("enabled").checked&&get("size").value==="medium","new profiles default to disabled");
    get("enabled").checked=true;get("corner").value="top_left";get("size").value="large";
    get("form").requestSubmit();await tick();
    check(saved.enabled&&saved.corner==="top_left"&&saved.size==="large"&&get("status").textContent.includes("已显示"),"saving applies the intended corner and scale");
    document.getElementById("settings-back").click();await tick();window.KagentSettings.open("pet");await tick();
    check(get("enabled").checked&&get("corner").value==="top_left"&&get("size").value==="large","reopening restores settings");
    fail=true;get("enabled").checked=false;get("form").requestSubmit();await tick();
    check(saved.enabled&&!get("retry").hidden&&get("status").textContent.includes("无法定位"),"native failure leaves the last confirmed setting intact");
    fail=false;get("retry").click();await tick();get("enabled").checked=false;get("form").requestSubmit();await tick();
    check(!saved.enabled&&get("status").textContent.includes("已关闭"),"disable is saved");
    await fetch("/report",{method:"POST",body:"ok"});
  }catch(e){await fetch("/report",{method:"POST",body:String(e.stack||e)});}
};
