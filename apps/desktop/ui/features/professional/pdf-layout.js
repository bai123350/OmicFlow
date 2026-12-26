"use strict";

// Coordinates are measured in the displayed orientation, independent of zoom.
// Aligned columns are candidates only. Keep the physical lines even for headers.
globalThis.OmicFlowPdfLayout = (() => {
  function lines(items, view, page, transform) {
    const fragments=[];
    let space=false;
    for(const item of items) {
      if(!item.str) continue;
      if(!item.str.trim()) {space=true;continue;}
      const leading=space||/^\s/.test(item.str);
      space=false;
      const [a,b,c,d,x,y]=transform(view.transform,item.transform);
      const h=Math.hypot(c,d)||Math.hypot(a,b);
      const angle=Math.atan2(b,a);
      const w=item.width*view.scale;
      const dx=Math.cos(angle), dy=Math.sin(angle);
      const xs=[x,x+dx*w,x+dy*h,x+dx*w+dy*h];
      const ys=[y,y+dy*w,y-dx*h,y+dy*w-dx*h];
      if(![...xs,...ys].every(Number.isFinite)) continue;
      fragments.push({text:item.str.trim(),leading,trailing:/\s$/.test(item.str),x:Math.min(...xs),y:Math.min(...ys),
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
          // PDF.js may return the space itself as a fragment. Preserve an
          // explicit separator even when its advance is already in the width.
          const signed=/[+−-]$/.test(prev.text)&&/^(?:\d|\.\d)/.test(f.text);
          const separate=prev.trailing||f.leading||(gap>row.h*.12&&!signed);
          prev.text+=(separate?" ":"")+f.text;
          prev.trailing=f.trailing;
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

  // Check both ends like quoted_value in research/numbers.rs. An isolated
  // minus glyph followed by whitespace must not make a positive value pinnable.
  function supports(text,raw) {
    if(!raw.trim()||[...text].length>1600) return false;
    const inside=new Set();
    for(const match of text.matchAll(/(?:[+−-]\s*)?(?:\d+(?:[.,]\d+)*|\.\d+)(?:[eE][+−-]?\d+)?/g)) {
      for(let i=1;i<match[0].length;i++) inside.add(match.index+i);
    }
    for(let i=text.indexOf(raw);i>=0;i=text.indexOf(raw,i+1)) {
      if(!inside.has(i)&&!inside.has(i+raw.length))return true;
    }
    return false;
  }

  function ocrLines(recognition,width,height,page) {
    const {engine,language,words}=recognition;
    // Work in pixels from the displayed, rotated page. Keep explicit word
    // boundaries so two measurements never become one when their boxes touch.
    const items=words.filter(w=>w.width>0&&w.height>0).map(w=>({
      str:" "+w.text, width:w.width,
      transform:[w.height,0,0,w.height,w.x,w.y+w.height],
    }));
    return lines(items,{width,height,scale:1},page,(_,m)=>m)
      .map(row=>({...row,ocr:{engine,language}}));
  }

  function context(tables,line) {
    // Equal values (and even identical captions) can occur in several tables.
    // Use the actual block from this layout, never search backwards by text.
    const t=tables.find(t=>t.header===line||t.caption===line||t.rows.includes(line)||
      t.footnotes.includes(line)||t.repeated.includes(line));
    return t?[t.caption,t.header,...t.footnotes].filter(item=>item&&item!==line):[];
  }

  function tables(rows) {
    // Re-run after the user recognizes a missing page.
    for(const row of rows) row.kind="text";
    const result=[];
    let table, caption;
    const aligned=(a,b)=>a.columns.length>=2 && a.columns.length===b?.columns.length &&
      a.columns.every((c,i)=>Math.abs(c.bounds[0]-b.columns[i].bounds[0])<25000);
    const isCaption=s=>/^(?:table\s*[\dIVX]+|表\s*[\d一二三四五六七八九十]+)/i.test(s);
    const isFoot=s=>/^(?:notes?\b|sources?\s*:|注[：: ]|脚注|[*†‡])/i.test(s);
    const value=c=>/^[≈≃<>≤≥~]?\s*[+−-]?\s*(?:\d|\.\d)/.test(c.text);
    const hasValues=r=>r.columns.slice(1).some(value);
    // A page can continue a table without repeating its header. Require the
    // preceding physical row to be data with the same numeric columns.
    const continues=(r,prev)=>prev?.kind==="row"&&aligned(r,prev)&&hasValues(r)&&
      r.columns.every((c,i)=>!i||value(c)===value(prev.columns[i]));
    for(let i=0;i<rows.length;i++) {
      const r=rows[i], next=rows[i+1];
      if(isCaption(r.text)) {
        r.kind="caption"; caption=r; table=null;
      } else if(table&&isFoot(r.text)) {
        r.kind="footnote";table.footnotes.push(r);
      } else if(table&&aligned(r,table.header)&&(r.page===table.lastPage||
        r.page===table.lastPage+1&&(r.text===table.header.text||continues(r,rows[i-1])))) {
        if(r.text===table.header.text) {r.kind="repeated_header"; table.repeated.push(r);}
        else {r.kind="row";table.rows.push(r);}
        table.lastPage=r.page;
      } else {
        table=null;
        if(r.page===next?.page && aligned(r,next) && !hasValues(r) &&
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
  return {lines,tables,supports,ocrLines,context};
})();
