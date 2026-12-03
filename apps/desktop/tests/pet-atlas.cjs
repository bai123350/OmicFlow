module.exports = async function petAtlasImport() {
  const get = id => document.getElementById("pet-" + id);
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const wait = async condition => {
    for (const end = performance.now() + 6000; performance.now() < end;) {
      if (condition()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error("Timed out waiting for pet settings: " + get("status").textContent);
  };
  const fileAt = (data, relative, type) => {
    const file = new File([data], relative.split("/").pop(), {type});
    Object.defineProperty(file, "webkitRelativePath", {value: "my-pet/" + relative});
    return file;
  };
  const selected = async (manifest, image, name) => {
    const transfer = new DataTransfer();
    transfer.items.add(fileAt(JSON.stringify(manifest), "pet.json", "application/json"));
    transfer.items.add(fileAt(image, name, image.type));
    get("folder").files = transfer.files;
    get("folder").dispatchEvent(new Event("change"));
    await wait(() => !get("fields").disabled);
  };
  const original = window.__TAURI__.core.invoke;
  let saved = {enabled:false, size:"medium", corner:"bottom_right", skin:"builtin"};
  let label = null, imports = 0;
  window.__TAURI__.core.invoke = async (command, args) => {
    if (command === "import_pet_atlas") {
      check(args instanceof Uint8Array, "raw IPC bytes");
      const size = new DataView(args.buffer).getUint16(0, true);
      const bytes = args.subarray(2 + size);
      check(bytes[0] === 137 && bytes[1] === 80, "always persist normalized PNG bytes");
      const bitmap = await createImageBitmap(new Blob([bytes], {type:"image/png"}));
      check(bitmap.width === 1536 && bitmap.height === 2288, "V2 dimensions");
      bitmap.close();
      label = new TextDecoder().decode(args.subarray(2, 2 + size));
      imports++;
      return label;
    }
    if (command === "save_pet_settings") saved = structuredClone(args.settings);
    if (command === "save_pet_settings" || command === "get_pet_settings") {
      return {...saved, visible:saved.enabled, atlas_name:label};
    }
    return original(command, args);
  };
  try {
    window.KagentSettings.open("pet");
    await wait(() => !get("fields").disabled);
    const canvas = document.createElement("canvas");
    canvas.width = 1536;
    canvas.height = 2288;
    const ctx = canvas.getContext("2d");
    ctx.fillStyle = "#427699";
    ctx.fillRect(0, 0, 100, 140);
    const source = type => new Promise(resolve => canvas.toBlob(resolve, type));
    for (const [index, ext] of ["png", "webp"].entries()) {
      const name = "art/sheet." + ext;
      await selected({spriteVersionNumber:2, displayName:"样本 " + ext, spritesheetPath:"./" + name},
        await source("image/" + ext), name);
      check(imports === index + 1 && label === "样本 " + ext && get("skin").value === "imported", "selected import: " + ext + " " + get("status").textContent);
    }
    const name = "art/sheet.png", valid = await source("image/png");
    for (const path of ["../art/sheet.png", "https://example.test/sheet.png", "other.png"]) {
      await selected({spriteVersionNumber:2, spritesheetPath:path}, valid, name);
      check(imports === 2 && get("skin").value === "imported", "out-of-directory or missing image rejected");
    }
    await selected({spriteVersionNumber:1, spritesheetPath:name}, valid, name);
    check(get("status").textContent.includes("V2") && imports === 2, "wrong manifest version rejected");
    canvas.width = 192;
    await selected({spriteVersionNumber:2, spritesheetPath:name}, await source("image/png"), name);
    check(get("status").textContent.includes("1536") && imports === 2, "wrong image size rejected");
    await selected({spriteVersionNumber:2, spritesheetPath:name}, valid.slice(0, 45), name);
    check(imports === 2, "truncated PNG rejected");
    get("enabled").checked = true;
    get("form").requestSubmit();
    await wait(() => !get("fields").disabled);
    check(saved.skin === "imported" && saved.enabled, "save selects imported sprite");
    get("skin").value = "builtin";
    get("form").requestSubmit();
    await wait(() => !get("fields").disabled);
    check(saved.skin === "builtin" && get("skin").options.length === 2, "bundled fallback keeps import available");
    canvas.width = 1536;
    for (const row of [0, 4, 5, 7]) {
      for (let frame = 0; frame < 8; frame++) {
        ctx.fillStyle = "rgb(" + (row * 30) + "," + (frame * 30) + ",80)";
        ctx.fillRect(frame * 192, row * 208, 192, 208);
      }
    }
    const sheet = await (await source("image/png")).arrayBuffer();
    const preview = document.createElement("iframe");
    preview.src = "/pet.html";
    document.body.append(preview);
    await wait(() => preview.contentWindow.OmicPet);
    const companion = preview.contentWindow;
    companion.__TAURI__ = {core:{invoke:async () => sheet}};
    await companion.OmicPet.reloadSkin();
    const drawing = preview.contentDocument.querySelector("canvas");
    const rgba = () => drawing.getContext("2d").getImageData(8, 8, 1, 1).data;
    for (const [phase, row] of [["idle",0], ["working",7], ["done",4], ["failed",5]]) {
      companion.OmicPet.show(phase);
      check(rgba()[0] === row * 30 && rgba()[1] === 0, "phase displays its first V2 cell");
    }
    if (!companion.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      await wait(() => rgba()[1] === 30);
    }
    companion.__TAURI__.core.invoke = async () => new ArrayBuffer(0);
    await companion.OmicPet.reloadSkin();
    check(drawing.width === 42 && preview.contentDocument.getElementById("axolotl").dataset.skin === "builtin", "builtin fallback redraws original pixel artwork");
    preview.remove();
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
};
