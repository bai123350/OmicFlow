"use strict";

// Coordinates are measured in the displayed orientation, independent of zoom.
// Aligned columns are candidates only. Keep the physical lines even for headers.
globalThis.OmicFlowPdfLayout = (() => {
  function lines(items, view, page, transform) {
    const fragments=[];
    for(const item of items) {
      if(!item.str?.trim()) continue;
      const [a,b,c,d,x,y]=transform(view.transform,item.transform);
      const h=Math.hypot(c,d)||Math.hypot(a,b);
      const angle=Math.atan2(b,a);
      const w=item.width*view.scale;
      const dx=Math.cos(angle), dy=Math.sin(angle);
      const xs=[x,x+dx*w,x+dy*h,x+dx*w+dy*h];
      const ys=[y,y+dy*w,y-dx*h,y+dy*w-dx*h];
      if(![...xs,...ys].every(Number.isFinite)) continue;
      fragments.push({text:item.str.trim(),x:Math.min(...xs),y:Math.min(...ys),
        right:Math.max(...xs),bottom:Math.max(...ys),base:y,h});
    }
    fragments.sort((a,b)=>a.base-b.base||a.x-b.x);
    const rows=[];
    for(const f of fragments) {
      let row=rows.at(-1);
      if(!row || f.base-row.base>Math.max(1,Math.min(f.h,row.h)*.28)) {
        row={base:f.base,h:f.h,parts:[]};
        rows.push(row);
      }
      row.parts.push(f);
    }
    const ppm=(n,max)=>Math.max(0,Math.min(1e6,Math.round(1e6*n/max)));
    return rows.map(row=>{
      const cells=[];
      for(const f of row.parts.sort((a,b)=>a.x-b.x)) {
        const prev=cells.at(-1),gap=f.x-prev?.right;
        if(!prev||gap>Math.max(6,row.h*.9)) cells.push({...f});
        else {
          prev.text+=(gap>row.h*.12?" ":"")+f.text;
          prev.right=Math.max(prev.right,f.right);
          prev.y=Math.min(prev.y,f.y);
          prev.bottom=Math.max(prev.bottom,f.bottom);
        }
      }
      const bounds=[1e6,1e6,0,0];
      const columns=cells.map(c=>{
        const box=[ppm(c.x,view.width),ppm(c.y,view.height),ppm(c.right,view.width),ppm(c.bottom,view.height)];
        box.forEach((n,i)=>{bounds[i]=i<2?Math.min(bounds[i],n):Math.max(bounds[i],n);});
        return {text:c.text,bounds:box};
      });
      return {page,bounds,columns,text:columns.map(c=>c.text).join(" "),kind:"text"};
    });
  }

  function tables(rows) {
    const result=[];
    let table, caption;
    const aligned=(a,b)=>a.columns.length>=2 && a.columns.length===b?.columns.length &&
      a.columns.every((c,i)=>Math.abs(c.bounds[0]-b.columns[i].bounds[0])<25000);
    const isCaption=s=>/^(?:table\s*[\dIVX]+|表\s*[\d一二三四五六七八九十]+)/i.test(s);
    const isFoot=s=>/^(?:notes?\b|sources?\s*:|注[：: ]|脚注|[*†‡])/i.test(s);
    for(let i=0;i<rows.length;i++) {
      const r=rows[i], next=rows[i+1];
      if(isCaption(r.text)) {
        r.kind="caption"; caption=r; table=null;
      } else if(table&&isFoot(r.text)) {
        r.kind="footnote";table.footnotes.push(r);
      } else if(table&&aligned(r,table.header)&&(r.page===table.lastPage||
        r.page===table.lastPage+1&&r.text===table.header.text)) {
        if(r.text===table.header.text) {r.kind="repeated_header"; table.repeated.push(r);}
        else {r.kind="row";table.rows.push(r);}
        table.lastPage=r.page;
      } else {
        table=null;
        if(r.page===next?.page && aligned(r,next) &&
          (caption||next.columns.slice(1).some(c=>/\d/.test(c.text)))) {
          r.kind="header";
          table={caption,header:r,rows:[],footnotes:[],repeated:[],lastPage:r.page};
          result.push(table);
        }
        caption=null;
      }
    }
    return result;
  }
  return {lines,tables};
})();
