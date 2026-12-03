const width = 1536, height = 2288, maxBytes = 16*1024*1024;
const fail = message => { throw Error(message); };
const dimensions = (w,h) => { if(w!==width || h!==height) fail("V2 图集尺寸应为 1536×2288。"); };
const ascii = (bytes,at) => String.fromCharCode(...bytes.subarray(at,at+4));

function checkedImage(buffer,ext) {
  const bytes=new Uint8Array(buffer), view=new DataView(buffer);
  if(ext==="png"){
    if(bytes.length<33 || ![137,80,78,71,13,10,26,10].every((byte,i)=>bytes[i]===byte) ||
        ascii(bytes,12)!=="IHDR" || view.getUint32(8)!==13) fail("PNG 文件头无效。");
    dimensions(view.getUint32(16),view.getUint32(20));
    const pieces=[bytes.subarray(0,8)];
    let chunks=0;
    for(let p=8;p+12<=bytes.length;){
      const size=view.getUint32(p),kind=ascii(bytes,p+4),end=p+12+size;
      if(++chunks>8192 || end>bytes.length || kind==="acTL" || kind==="fcTL" || kind==="fdAT" || (kind==="IHDR"&&p!==8)) fail("请选择完整的静态 PNG 图集。");
      // Only pass pixel chunks to the decoder, excluding unrelated embedded profiles and text.
      if(["IHDR","PLTE","tRNS","IDAT","IEND"].includes(kind)) pieces.push(bytes.subarray(p,end));
      if(kind==="IEND"){
        if(size || end!==bytes.length) fail("PNG 的结束标记无效。");
        return new Blob(pieces,{type:"image/png"});
      }
      p=end;
    }
    fail("PNG 文件不完整。");
  }
  if(bytes.length<24 || ascii(bytes,0)!=="RIFF" || ascii(bytes,8)!=="WEBP" || view.getUint32(4,true)!==bytes.length-8) fail("WebP 文件头无效。");
  const u24=p=>bytes[p]|(bytes[p+1]<<8)|(bytes[p+2]<<16);
  let frames=0,p=12,chunks=0;
  while(p+8<=bytes.length){
    const kind=ascii(bytes,p),length=view.getUint32(p+4,true),start=p+8,end=start+length;
    if(++chunks>8192 || end>bytes.length || kind==="ANIM" || kind==="ANMF") fail("请选择完整的静态 WebP 图集。");
    if(kind==="VP8X"){
      if(length!==10 || bytes[start]&2) fail("请选择静态 WebP 图集。");
      dimensions(u24(start+4)+1,u24(start+7)+1);
    }
    if(kind==="VP8L"){
      if(length<5 || bytes[start]!==47) fail("WebP 无损数据无效。");
      const dims=view.getUint32(start+1,true);
      dimensions((dims&16383)+1,((dims>>>14)&16383)+1); frames++;
    }
    if(kind==="VP8 "){
      if(length<10 || bytes[start]&1 || bytes[start+3]!==157 || bytes[start+4]!==1 || bytes[start+5]!==42) fail("WebP 图像数据无效。");
      dimensions(view.getUint16(start+6,true)&16383,view.getUint16(start+8,true)&16383);frames++;
    }
    p=end+(length%2);
  }
  if(p!==bytes.length || frames!==1) fail("WebP 必须只包含一幅静态图像。");
  return new Blob([bytes],{type:"image/webp"});
}

export async function readPetFolder(files) {
  if(!files.length || files.length>256) fail("请选择一个最多包含 256 个文件的宠物目录。");
  const input=Array.from(files), folder=input[0].webkitRelativePath.split("/")[0];
  const manifest=input.find(file=>file.webkitRelativePath===folder+"/pet.json");
  if(!folder || !manifest || manifest.size>16*1024) fail("目录根部需要包含不超过 16 KiB 的 pet.json。");
  let info;
  try{info=JSON.parse(await manifest.text());}catch{fail("pet.json 格式无效。");}
  if(info?.spriteVersionNumber!==2 || typeof info.spritesheetPath!=="string") fail("请选择包含 spritesheetPath 的 V2 宠物。");
  const path=info.spritesheetPath.replace(/^(?:\.\/)+/,""),parts=path.split("/");
  if(path.length>512 || /[\\:\x00-\x1f\x7f?#]/.test(path) || parts.some(s=>!s || s==="." || s==="..")) fail("图集必须使用宠物目录内的相对路径。");
  const ext=/\.(png|webp)$/i.exec(path)?.[1].toLowerCase();
  const file=input.find(f=>f.webkitRelativePath===folder+"/"+path);
  if(!ext || !file || !file.size || file.size>maxBytes) fail("需要清单指定的本地 PNG 或 WebP 图集，最大 16 MiB。");
  const fromManifest=info.displayName || info.name || folder;
  if(typeof fromManifest!=="string") fail("宠物名称无效。");
  const name=fromManifest.trim(), label=new TextEncoder().encode(name);
  if(!label.length || label.length>256 || [...name].length>80 || /[\x00-\x1f\x7f]/.test(name)) fail("宠物名称无效。");
  const source=checkedImage(await file.arrayBuffer(),ext);
  const bitmap=await createImageBitmap(source);
  const canvas=document.createElement("canvas");
  try{
    dimensions(bitmap.width,bitmap.height);
    canvas.width=width;canvas.height=height;
    canvas.getContext("2d").drawImage(bitmap,0,0);
    const png=await new Promise(resolve=>canvas.toBlob(resolve,"image/png"));
    if(!png || png.size>maxBytes) fail("转换后的 PNG 超过 16 MiB。");
    const data=new Uint8Array(2+label.length+png.size);
    new DataView(data.buffer).setUint16(0,label.length,true); data.set(label,2);
    data.set(new Uint8Array(await png.arrayBuffer()),2+label.length);
    return data;
  } finally {bitmap.close();canvas.width=canvas.height=0;}
}
