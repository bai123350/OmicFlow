"use strict";
(() => {
  const figure=document.getElementById("axolotl");
  const canvas=figure.querySelector("canvas");
  const ctx=canvas.getContext("2d");
  const caption=document.getElementById("pet-caption");
  const phases={idle:"待命",working:"工作中",done:"已完成",failed:"需检查"};
  const clips={
    idle:{row:0,frames:[280,110,110,140,140,320]},
    working:{row:7,frames:[120,120,120,120,120,220]},
    done:{row:4,frames:[140,140,140,140,280]},
    failed:{row:5,frames:[140,140,140,140,140,140,140,240]}
  };
  const motion=matchMedia("(prefers-reduced-motion: reduce)");
  let sprite=null, revision=0, frameTimer;
  let timer;
  function rect(color,x,y,w,h) {ctx.fillStyle=color;ctx.fillRect(x,y,w,h);}
  function rows(color,lines) {for(const [x,y,w,h=1] of lines) rect(color,x,y,w,h);}
  // Original pixel drawing of a pale axolotl with branching gills and a curled tail.
  function draw(phase) {
    ctx.clearRect(0,0,canvas.width,canvas.height);
    const outline="#593d60", pink="#ef91a4", light="#ffdfcd", shadow="#dba6b8", tip="#fcbbb2";
    rows("#847484",[[8,26,22],[12,27,14]]);
    rows(outline,[[24,16,7,7],[29,17,5,5],[32,15,4,5],[35,12,3,6],[37,10,3,5]]);
    rows(pink,[[27,18,6,3],[32,17,3,2],[35,15,2,2],[37,12,2,3]]);
    rows(tip,[[37,11,2,1],[35,14,2],[32,16,3]]);
    rows(outline,[[13,16,14,1],[10,17,18,1],[8,18,22,4],[9,22,21,2],[11,24,16],[11,25,5],[23,25,4]]);
    rows(shadow,[[11,18,15],[9,19,19,3],[11,22,17],[12,23,14],[12,24,3],[23,24,3]]);
    rows(light,[[14,17,11],[11,18,16],[10,19,17,2],[11,21,15],[13,22,11]]);
    const gills=[[6,4,2,3],[8,6,2,4],[9,9,3,3],[2,8,3,2],[4,10,4,2],[7,11,5,2],[1,14,4,2],[4,13,5,2],[8,12,4,2]];
    for(const [x,y,w,h] of gills) {
      rect(outline,x,y,w,h); rect(outline,36-x-w,y,w,h);
      rect(pink,x,y,w,Math.max(1,h-1)); rect(pink,36-x-w,y,w,Math.max(1,h-1));
    }
    rows(tip,[[6,4,2],[28,4,2],[2,8,3],[31,8,3],[1,14,3],[32,14,3]]);
    rows(outline,[[13,8,11],[10,9,16],[8,10,20],[7,11,22,5],[8,16,20,2],[10,18,16],[13,19,10]]);
    rows(light,[[13,9,11],[10,10,16],[9,11,18],[8,12,20,4],[9,16,18],[11,17,14],[14,18,8]]);
    rows("#fff3e1",[[13,10,7],[10,11,4],[9,12,2]]);
    rows(pink,[[9,15,3],[24,15,3]]);
    if(phase==="done") {
      rows(outline,[[11,13,1],[12,12,2],[14,13,1],[21,13,1],[22,12,2],[24,13,1],[16,15,1],[17,16,3],[20,15,1]]);
    } else {
      rows(outline,[[12,12,2,3],[22,12,2,3],[17,16,3]]);
      rows("#fff9ef",[[12,12,1],[22,12,1]]);
      if(phase==="failed") rows(outline,[[11,10,2],[13,11,2],[21,11,2],[23,10,2]]);
      if(phase==="working") rows("#f5cb59",[[33,6,1,3],[32,7,3],[36,3,2]]);
    }
  }
  function paint(phase) {
    clearTimeout(frameTimer);
    figure.dataset.skin=sprite?"imported":"builtin";
    canvas.setAttribute("aria-label",sprite?"自定义桌面宠物":"原创像素小螈");
    if(!sprite){
      canvas.width=42;canvas.height=29;
      draw(phase);
      return;
    }
    canvas.width=192;canvas.height=208;
    ctx.imageSmoothingEnabled=false;
    const {row,frames}=clips[phase];
    let frame=0;
    function step(){
      ctx.clearRect(0,0,canvas.width,canvas.height);
      ctx.drawImage(sprite,frame*192,row*208,192,208,0,0,192,208);
      if(!motion.matches){
        frameTimer=setTimeout(step,frames[frame]);
        frame=(frame+1)%frames.length;
      }
    }
    step();
  }
  async function reloadSkin(){
    const current=++revision;
    let next=null;
    try{
      const bytes=await window.__TAURI__?.core?.invoke("read_pet_atlas");
      if(bytes?.byteLength){
        next=await createImageBitmap(new Blob([bytes],{type:"image/png"}));
        if(next.width!==1536 || next.height!==2288){next.close();next=null;}
      }
    }catch{/* A missing or damaged atlas falls back to the bundled companion. */}
    if(current!==revision){next?.close();return;}
    sprite?.close();
    sprite=next;
    paint(figure.dataset.phase);
  }
  function show(phase) {
    if(!Object.hasOwn(phases,phase))return;
    clearTimeout(timer);
    figure.dataset.phase=phase;
    caption.textContent=phases[phase];
    paint(phase);
    if(phase==="done"||phase==="failed") timer=setTimeout(()=>show("idle"),6000);
  }
  window.OmicPet={show,reloadSkin};
  motion.addEventListener("change",()=>paint(figure.dataset.phase));
  show("idle");
  reloadSkin();
})();
