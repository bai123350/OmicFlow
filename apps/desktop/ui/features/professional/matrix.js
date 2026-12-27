"use strict";

window.OmicFlowLab.register({
  id:"matrix", title:["证据表","Evidence table"],
  mount(root,{tr,invoke,active,projectPath,sessionId,options,beforeLeave,signal}) {
    const states={
      reported:tr("已报告","Reported"), not_reported:tr("材料未报告","Not reported in source"),
      unread:tr("未读到","Unread"), conflict:tr("提取冲突","Conflicting extractions"),
    };
    const levels={abstract:tr("摘要","Abstract"),full_text:tr("全文摘录","Full text excerpt"),bibliography:tr("题录","Record")};
    const el=(tag,text="",className="")=>Object.assign(document.createElement(tag),{textContent:text,className});
    const note=text=>el("p",text,"lab-muted");
    function group(cls,...items) {
      const panel=el("div","",cls);
      panel.append(...items);
      return panel;
    }
    const row=(...items)=>group("lab-row",...items);
    function details(title,...children) {
      const box=el("details","","lab-panel");
      box.append(el("summary",title),group("lab-stack",...children));
      return box;
    }
    function button(action,label,fn,primary=false) {
      const b=el("button",label,primary?"lab-primary":"");
      b.type="button"; b.dataset.action=action; b.onclick=fn;
      return b;
    }
    function text(name,value="",maxLength=80,lines=1) {
      const input=el(lines===1?"input":"textarea");
      if(lines!==1) input.rows=lines;
      Object.assign(input,{name,value,maxLength});
      return input;
    }
    const label=(name,input)=>{
      const title=el("label",name);
      title.append(input);
      return title;
    };
    function menu(name,entries) {
      const select=el("select");
      select.name=name;
      for(const [key,text] of entries) select.add(new Option(text,key));
      return select;
    }
    function tick(name,caption,checked=false) {
      const label=el("label","","matrix-tick");
      const input=Object.assign(el("input"),{type:"checkbox",name,checked});
      label.append(input,el("span",caption));
      return {label,input};
    }

    const status=el("p"), panel=group("lab-stack"), editor=group("lab-stack lab-panel matrix-editor");
    status.setAttribute("role","status");
    root.classList.add("lab-stack");
    root.append(status,panel);
    let data, papers, busy=false, page=0, search="", visibleFields;
    const size=12;
    let stopPdf;
    const edits=new Set();
    const discard=()=>window.confirm(tr("放弃尚未保存的修改？","Discard unsaved edits?"));
    beforeLeave(()=>!busy&&(!edits.size||discard()));
    function report(message,error=false) {
      status.className=error?"lab-error":"lab-muted";
      status.textContent=message;
      if(message&&active()) status.scrollIntoView({block:"nearest"});
    }
    const read=(study,round)=>send({action:"read",...(study?{study}:{}),...(round?{round}:{})});
    async function send(request) {
      if(!active()||busy) return;
      const {action}=request;
      if(action==="export"&&edits.size) {
        report(tr("请先保存或放弃尚未提交的修改。","Save or discard edits before export."),true);
        return;
      }
      if([...edits].some(name=>name!==action)&&!discard()) return;
      if(action!=="read") Object.assign(request,{study:data.study,round:data.round,revision:data.revision});
      busy=panel.inert=true;
      root.setAttribute("aria-busy","true");
      report("");
      try {
        const result=await invoke("evidence_matrix",{projectPath,sessionId,request});
        if(!active()) return;
        if(result.preview) return result.preview;
        if(action==="export") {
          report("CSV · "+result.csv_path+"　BibTeX · "+result.bib_path);
          return;
        }
        if(result.round!==data?.round||result.study!==data?.study) {
          page=0; search=""; visibleFields=null;
        }
        if(action==="row") {
          search="";
          const at=result.rows.findIndex(r=>r.paper===request.paper&&r.condition===request.condition);
          page=Math.max(0,Math.floor(at/size));
        }
        const offset=panel.querySelector(".matrix-sheet")?.scrollLeft||0;
        edits.clear();
        stopPdf?.();
        data=result;
        papers=new Map(data.papers.map(p=>[p.id,p]));
        render();
        const sheet=panel.querySelector(".matrix-sheet");
        if(sheet) sheet.scrollLeft=offset;
        if(action==="history") edit(request);
        if(action==="cell") {
          const cell=[...panel.querySelectorAll("tr[data-paper]")].find(r=>r.dataset.paper===request.paper&&r.dataset.condition===request.condition);
          const button=[...(cell?.querySelectorAll("button")||[])].find(b=>b.dataset.field===request.field);
          requestAnimationFrame(()=>{if(active()&&button?.isConnected) button.focus();});
        }
      } catch(error) {
        if(active()) {
          report(String(error),true);
          if(!data) panel.replaceChildren(button("reload",tr("读取当前课题","Read current study"),()=>read()));
        }
      } finally {
        busy=panel.inert=false;
        root.removeAttribute("aria-busy");
      }
    }
    function setup() {
      const fields=text("fields","",3300,3);
      fields.placeholder=tr("研究设计\n样本量\n效应量","Study design\nSample size\nEffect size");
      const columns=()=>fields.value.split("\n").map(s=>s.trim()).filter(Boolean);
      const create=button("fields",tr("添加字段","Add fields"),()=>send({action:"fields",fields:columns()}),true);
      create.disabled=true;
      fields.oninput=()=>{
        create.disabled=!columns().length;
        if(create.disabled) edits.delete("fields");else edits.add("fields");
      };
      const addFields=details(tr("自定义字段","Custom fields"),
        label(tr("每行一个名称，每项最多 80 字，共限 40 列","One per line, 80 characters each, 40 total"),fields),create);
      addFields.open=!data.fields.length;
      const paper=menu("paper",data.papers.filter(p=>!p.blocked).map(p=>[p.id,p.title+" · "+p.key]));
      const condition=text("condition");
      const add=button("row",tr("添加观测行","Add observation"),()=>send({
        action:"row",paper:paper.value,condition:condition.value.trim()
      }),true);
      add.disabled=true;
      condition.oninput=()=>{
        add.disabled=!condition.value.trim()||!paper.value;
        if(!condition.value.trim()) edits.delete("row");else edits.add("row");
      };
      const addRow=details(tr("同一篇分行","Split by condition"),
        label(tr("论文","Paper"),paper),label(tr("另一个时间点、亚组或条件","Time point, subgroup or condition"),condition),add);
      const settings=group("matrix-settings",addFields,addRow);
      if(data.fields.length) {
        const checks=data.fields.map(field=>{
          const option=tick("column",field,!visibleFields||visibleFields.has(field));
          option.input.dataset.export=field;
          return option;
        });
        const quotes=tick("quotes",tr("导出原句（需有分享权限）","Include quotations if permitted"));
        const selected=()=>data.fields.filter((field,i)=>checks[i].input.checked);
        const save=button("export",tr("导出 CSV 与 BibTeX","Export CSV & BibTeX"),
          ()=>send({action:"export",fields:selected(),quotes:quotes.input.checked}),true);
        const changed=()=>{
          visibleFields=new Set(selected());
          save.disabled=!visibleFields.size;
        };
        checks.forEach(check=>check.input.onchange=changed);
        save.disabled=!selected().length;
        settings.append(details(tr("导出字段","Export columns"),group("matrix-checks",...checks.map(t=>t.label)),quotes.label,
          note(tr("未确认的值会标记，失效的值留空。备注与全文不导出。","Unconfirmed entries are marked. Stale values are omitted, as are notes and full texts.")),save));
      }
      return settings;
    }
    function grid() {
      const searchBox=text("search",search,256);
      searchBox.type="search";
      searchBox.placeholder=tr("查标题、引用键或条件","Find title, key or condition");
      searchBox.setAttribute("aria-label",searchBox.placeholder);
      const prev=button("previous",tr("上一页","Previous"),()=>{page--;draw();});
      const next=button("next",tr("下一页","Next"),()=>{page++;draw();});
      const count=note("");
      const sheet=group("matrix-sheet");
      sheet.tabIndex=0;
      sheet.setAttribute("role","region");
      sheet.setAttribute("aria-label",tr("纳入论文的证据表","Evidence for included papers"));
      const table=el("table");
      const headings=el("tr");
      for(const title of [tr("论文与条件","Paper and condition"),...data.fields]) {
        const h=el("th",title); h.scope="col";headings.append(h);
      }
      const body=el("tbody");
      table.createTHead().append(headings);
      table.append(body); sheet.append(table);
      function draw() {
        const query=search.toLowerCase().trim();
        const matches=data.rows.filter(r=>{
          const p=papers.get(r.paper);
          return !query||[p.title,p.key,r.condition].some(x=>x.toLowerCase().includes(query));
        });
        const pages=Math.ceil(matches.length/size);
        page=Math.max(0,Math.min(pages-1,page));
        count.textContent=matches.length+tr(" 行"," rows")+(pages>1?" · "+(page+1)+" / "+pages:"");
        prev.hidden=next.hidden=pages<=1;
        prev.disabled=!page; next.disabled=page>=pages-1;
        body.replaceChildren();
        for(const {paper,condition,cells} of matches.slice(page*size,(page+1)*size)){
          const record=papers.get(paper);
          const line=el("tr");
          line.dataset.paper=paper;
          line.dataset.condition=condition;
          const title=el("th",record.title);
          title.scope="row";
          title.append(note(record.key),el("strong",condition||tr("主记录","Main")));
          if(record.blocked) title.append(el("p",tr("来源待复核","Review source"),"lab-error"));
          line.append(title);
          for(const field of data.fields) {
            const item=Object.hasOwn(cells,field)?cells[field]:null;
            const state=item?.state||"unread", stale=Boolean(record.blocked||item?.stale);
            const display=state==="reported"?[item.normalized||item.raw,item.unit].filter(Boolean).join(" "):states[state];
            const cell=button("history",display,()=>send({action:"history",paper,condition,field}));
            cell.dataset.field=field;
            cell.dataset.state=state;
            cell.dataset.stale=String(stale);
            if(stale||item) cell.append(el("small",stale?tr("待复查","Recheck"):item.confirmed?tr("已确认","Confirmed"):tr("待确认","Unconfirmed")));
            const td=el("td");
            td.append(cell);line.append(td);
          }
          body.append(line);
        }
      }
      searchBox.oninput=()=>{search=searchBox.value;page=0;draw();};
      draw();
      return group("lab-stack",row(searchBox,count,prev,next),sheet);
    }
    function conversion() {
      const field=menu("conversionField",data.fields.map(f=>[f,f]));
      const unit=menu("target",["cm","mm","m","km","mg","g","kg"].map(u=>[u,u]));
      const actor=text("operator");
      const preview=group("lab-stack"),log=group("lab-stack");
      const reasons={unchanged:tr("无需变更","Unchanged"),unread:tr("未读到","Unread"),
        unreported:tr("未报告或冲突","Not reported or conflicting"),stale:tr("来源失效","Stale"),
        number:tr("不是受支持的十进制数","Unsupported decimal"),unit:tr("量纲不符或单位不受支持","Unsupported or incompatible unit"),
        note:tr("转换说明将超出备注长度","Note would exceed limit")};
      function clear() {preview.replaceChildren();}
      actor.oninput=unit.onchange=field.onchange=clear;
      async function show(batch) {
        clear();
        const request=batch?{action:"undo_conversion",batch}:{action:"convert",field:field.value,target:unit.value};
        request.actor=actor.value.trim();
        if(!request.actor) {actor.focus();report(tr("请填写操作者署名。","Enter the operator name."),true);return;}
        const result=await send(request);
        if(!result||!preview.isConnected) return;
        const {rows,batch:info,token}=result;
        const same=rows.filter(v=>v.status==="unchanged").length;
        preview.append(el("strong",info.field+" · "+info.rule+" · "+info.actor),
          note(info.count+tr(" 项变更，"," changes, ")+same+tr(" 项无需变更，"," unchanged, ")+(rows.length-info.count-same)+tr(" 项跳过"," skipped")));
        for(const item of rows) {
          const title=[papers.get(item.paper)?.title,item.condition,item.revision?"v"+item.revision:""].filter(Boolean).join(" · ");
          const before=[item.before,item.unit].filter(Boolean).join(" ");
          const after=item.status==="change"?"→ "+item.after+" "+item.target:reasons[item.status];
          preview.append(note([title,before,after].filter(Boolean).join("　")));
        }
        if(info.count) preview.append(button("confirm-conversion",batch?tr("确认整批撤回","Confirm reversal"):tr("确认整批换算","Confirm conversion"),
          ()=>send({...request,token}),true));
      }
      const history=Object.entries(data.conversions||{}).reverse();
      const reversed=new Set(history.map(([,v])=>v.undo));
      for(const [id,b] of history) {
        const line=row(note("v"+id+" · "+b.field+" × "+b.count+" · "+b.actor+" · "+b.rule+(b.undo?tr(" · 撤回 v"," · reverses v")+b.undo:"")));
        if(!b.undo&&!reversed.has(Number(id))) line.append(button("preview-undo",tr("预览撤回","Preview undo"),()=>show(Number(id))));
        log.append(line);
      }
      return details(tr("批量换算与撤回","Unit conversions and reversals"),
        note(tr("覆盖本列所有行，优先使用规范值。仅支持长度与质量的十进制精确换算，不舍入。原值和引句保留。",
          "All rows in this column. Uses normalized values first. Exact decimal length and mass conversions without rounding. Preserves raw values and quotes.")),
        row(label(tr("换算字段","Column"),field),label(tr("目标单位","Target unit"),unit)),label(tr("操作者","Operator"),actor),
        row(button("preview-conversion",tr("预览换算","Preview conversion"),()=>show())),preview,log);
    }
    function render() {
      editor.hidden=true;
      editor.replaceChildren();
      const header=row(el("h3",tr("证据表","Evidence table")));
      if(data.round) {
        const rounds=menu("round",data.rounds.map(id=>[id,tr("筛选轮次 ","Round ")+id]));
        rounds.setAttribute("aria-label",tr("筛选轮次","Screening round"));
        rounds.value=data.round;
        rounds.onchange=()=>{
          const value=Number(rounds.value);
          rounds.value=data.round;
          read(data.study,value);
        };
        header.append(rounds,note(data.papers.length+tr(" 篇"," papers")));
      }
      header.append(button("reload",tr("刷新","Refresh"),()=>read(data.study,data.round)),
        button("screening",tr("查看文献批筛","Screening"),()=>window.OmicFlowLab.open("screening",{study:data.study,round:data.round})));
      panel.replaceChildren(header);
      if(!data.papers.length) {
        panel.append(note(tr("请先到文献批筛中人工纳入至少一篇论文。","First include at least one paper in Screening.")));
        return;
      }
      panel.append(setup());
      if(data.fields.length) panel.append(conversion(),note(tr("点击单元格查看原文或填写记录。规范值优先显示，旧版本保留在修改记录中。",
        "Select a cell to trace or edit it. Normalized values take priority. Prior versions remain available.")),grid(),editor);
    }
    function edit({paper,field,condition}) {
      const record=papers.get(paper);
      const title=el("h3",[field,condition,record.title].filter(Boolean).join(" · "));
      const close=button("close",tr("关闭单元格","Close cell"),()=>{
        if(edits.has("cell")&&!discard()) return;
        edits.delete("cell");
        stopPdf?.();
        editor.hidden=true;editor.replaceChildren();
      });
      const head=row(title,close);
      const versions=menu("history",data.history.map(cell=>[cell.revision,"v"+cell.revision+" · "+cell.created]));
      const history=label(tr("修改记录","Revision history"),versions);
      const body=group("lab-stack");
      editor.replaceChildren(head,body);
      editor.hidden=false;
      if(data.history.length) head.append(history);
      function selectVersion(cell) {
        stopPdf?.();
        let pdf=cell?.pdf||null;
        const archived=!!cell&&cell!==data.history[0];
        const readonly=archived||record.blocked;
        const readable=s=>["abstract","full_text"].includes(s?.level)&&!!s.text.trim();
        const sources=record.sources;
        const title=s=>{
          const info=["v"+s.version,s.database,levels[s.level]||s.level,s.locator];
          if(s.page!=null) info.push(tr("页 ","p. ")+s.page);
          return info.filter(Boolean).join(" · ");
        };
        const source=menu("source",[["",tr("未定位来源","No linked source")],...sources.map((s,i)=>[i,title(s)])]);
        const found=cell?sources.findIndex(s=>s.version===cell.version&&s.digest===cell.digest&&s.locator===cell.locator)
          :sources.findIndex(readable);
        source.value=found>=0?String(found):(!cell&&sources.length?"0":"");
        const linked=()=>sources[source.value];
        const state=menu("state",Object.entries(states));
        state.value=cell?.state||(readable(linked())?"reported":"unread");
        const raw=text("raw",cell?.raw,360), normalized=text("normalized",cell?.normalized,360);
        const unit=text("unit",cell?.unit);
        const values=group("matrix-values",label(tr("原值","Raw value"),raw),
          label(tr("规范值","Normalized value"),normalized),label(tr("单位","Unit"),unit));
        const quote=text("quote",cell?.quote,800,3);
        const passage=el("pre","","matrix-text"), digest=note("");
        const reason=text("note",cell?.note,600,2);
        const confirmed=tick("confirmed",tr("已由人工核对","Manually verified"),cell?.confirmed);
        const use=button("use-quote",tr("将所选文字填入原句","Use selection as quote"),()=>{
          const selection=window.getSelection();
          if(!selection.rangeCount||!passage.contains(selection.getRangeAt(0).commonAncestorContainer)||!selection.toString().trim()) {
            report(tr("请先在当前来源中选取文字。","Select text in this source first."),true);
            return;
          }
          if([...selection.toString()].length>800) {
            report(tr("所选原句超过 800 字。","The passage exceeds 800 characters."),true);
            return;
          }
          quote.value=selection.toString();
          changed();highlight();
        });
        use.onmousedown=e=>e.preventDefault();
        const excerpt=group("lab-stack",label(tr("原句 · 逐字引用","Exact quotation"),quote),use);
        const guide=note("");
        const save=button("save",tr("保存新版本","Save revision"),()=>{
          const measured=state.value==="reported";
          const s=linked();
          send({action:"cell",paper,field,condition,value:{
            ...(measured&&pdf?{pdf}:{}),
            state:state.value,raw:measured?raw.value:"",normalized:measured?normalized.value:"",
            unit:measured?unit.value:"",quote:state.value!=="unread"?quote.value:"",
            confirmed:confirmed.input.checked,note:reason.value,version:s?.version??null,locator:s?.locator||""
          }});
        },true);
        const form=group("lab-stack",label(tr("报告状态","Reporting status"),state),values,excerpt,
          label(tr("备注 · 记录转换依据或冲突原因","Note · explain conversions or conflicts"),reason),
          guide,confirmed.label,save);
        const context=group("lab-stack",label(tr("来源版本与页码","Source and page"),source),digest,passage);
        if(record.urls.length) context.append(details(tr("文献链接","Source URLs"),...record.urls.map(url=>el("p",url))));
        const candidates=(data.suggestions||[]).map(item=>({
          item,index:sources.findIndex(s=>s.version===item.version&&s.locator===item.locator&&readable(s)&&
            s.text.includes(item.quote)&&item.quote.includes(item.raw))
        })).filter(c=>c.index>=0);
        let useCandidate;
        if(candidates.length&&!readonly) {
          const choices=menu("candidate",candidates.map(({item,index},i)=>[i,
            [item.raw,item.unit,title(sources[index])].filter(Boolean).join(" · ")]));
          const preview=el("p",candidates[0].item.quote);
          choices.onchange=()=>{preview.textContent=candidates[choices.value].item.quote;};
          useCandidate=button("use-candidate",tr("填入草稿","Use as draft"),()=>{
            if(edits.has("cell")) return;
            const {item,index}=candidates[choices.value];
            if(pdf) resetRegion();
            source.value=index;
            state.value="reported";
            raw.value=item.raw;
            unit.value=item.unit;
            quote.value=item.quote;
            normalized.value=reason.value="";
            raw.dispatchEvent(new Event("input"));highlight();
          });
          form.prepend(group("lab-panel lab-stack matrix-suggestions",
            label(tr("字段名匹配的候选摘录","Candidates matching the field name"),choices),preview,
            note(tr("请核对观测条件。填入后须另行确认和保存。","Check the observation conditions. Confirm and save separately.")),useCandidate));
        }
        const split=group("matrix-split",context,form);
        const region=group("lab-stack");
        const location=details(tr("PDF 原文定位","PDF source region"),region);
        function resetRegion(next=null) {
          pdf=next;
          changed();
          openRegion();
        }
        function openRegion() {
          stopPdf?.();
          region.replaceChildren(note(tr("辅助定位只记录指纹、页码、区域和所在行。仍需核对归档原句。","Pins the fingerprint, page, bounds and line. Check the archived quotation separately.")));
          if(pdf) {
            region.append(note("p. "+pdf.page+" · "+pdf.text+" · SHA-256 "+pdf.sha256));
            if(!readonly) region.append(button("remove-pdf",tr("移除定位","Remove locator"),()=>resetRegion()));
          }
          const controller=new AbortController();
          const stop=()=>controller.abort();
          signal.addEventListener("abort",stop,{once:true});
          stopPdf=()=>{signal.removeEventListener("abort",stop);stop();};
          if(pdf?.ocr) region.append(note("OCR · "+pdf.ocr.engine+" · "+pdf.ocr.language));
          window.OmicFlowPdf.viewer(region,{tr,signal:controller.signal,invoke},pdf,readonly||pdf?null:{raw,apply:resetRegion});
        }
        openRegion();
        location.open=!!pdf;
        body.replaceChildren(split,location);
        if(cell?.stale||record.blocked) body.prepend(el("p",tr("来源变更或无法定位，导出时会留空。","Source unavailable or changed. This cell will be blank on export."),"lab-error"));
        if(cell?.version) body.prepend(note(tr("记录所用版本 ","Saved source ")+"v"+cell.version+" · "+cell.locator+
          (cell.page==null?"":" · "+tr("页 ","p. ")+cell.page)+" · SHA-256 "+cell.digest));
        if(archived) body.prepend(note(tr("旧版本只读。","Previous revisions are read-only.")));
        const batch=data.conversions?.[cell?.revision];
        if(batch) body.prepend(note(batch.rule+" · "+batch.actor+(batch.undo?tr(" · 撤回 v"," · reverses v")+batch.undo:"")));
        function highlight() {
          const s=linked();
          const content=s?.text||"";
          digest.textContent=s?"SHA-256 "+s.digest:"";
          const i=quote.value&&state.value!=="unread"?content.indexOf(quote.value):-1;
          if(i<0) passage.textContent=content||tr("此来源暂无可核对的原文。","No source passage is available.");
          else {
            const mark=el("mark",quote.value);
            passage.replaceChildren(content.slice(0,i),mark,content.slice(i+quote.value.length));
            passage.scrollTop=Math.max(0,mark.offsetTop-50);
          }
        }
        function sync() {
          const hasText=readable(linked());
          const unread=state.value==="unread", reported=state.value==="reported";
          for(const option of state.options) option.disabled=option.value!=="unread"&&!hasText;
          values.hidden=!reported;
          excerpt.hidden=unread;
          use.disabled=readonly||!hasText;
          if(useCandidate) useCandidate.disabled=edits.has("cell");
          save.disabled=readonly||(!hasText&&!unread);
          if(!hasText) guide.textContent=tr("仅有题录时只能记录为未读到。","Metadata alone only permits Unread.");
          else if(reported) guide.textContent=tr("原句需含完整原值。规范值不同时须解释转换。","Quote the full raw value. Explain any normalization.");
          else if(state.value==="not_reported") guide.textContent=tr("未报告仅指当前所选材料。","Not reported applies only to this source.");
          else if(state.value==="conflict") guide.textContent=tr("请在备注中说明冲突。","Describe the conflict in the note.");
          else guide.textContent="";
        }
        function changed() {
          edits.add("cell");
          confirmed.input.checked=false;
          sync();
        }
        for(const control of [raw,normalized,unit,quote,reason]) control.oninput=changed;
        quote.onchange=highlight;
        source.onchange=()=>{
          if(pdf) resetRegion();
          if(!readable(linked())) state.value="unread";
          changed();highlight();
        };
        state.onchange=()=>{changed();highlight();};
        confirmed.input.onchange=()=>{edits.add("cell");sync();};
        for(const item of [raw,normalized,unit,quote,reason]) item.readOnly=readonly;
        state.disabled=source.disabled=confirmed.input.disabled=readonly;
        sync();highlight();
        versions.onchange=()=>{
          if(edits.has("cell")&&!discard()) {versions.value=cell.revision;return;}
          edits.delete("cell");
          selectVersion(data.history.find(v=>v.revision===Number(versions.value)));
        };
      }
      selectVersion(data.history[0]);
      editor.scrollIntoView({block:"start"});
    }
    return read(options?.study,options?.round);
  },
});
