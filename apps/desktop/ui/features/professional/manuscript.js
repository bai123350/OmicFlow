"use strict";

window.OmicFlowLab.register({
  id:"manuscript", title:["论文写作","Manuscript"],
  async mount(root, {projectPath,sessionId,invoke,tr,active,beforeLeave}) {
    const call = request => invoke("manuscript_workspace",{projectPath,sessionId,request});
    const section = heading => ({heading,text:"",citations:[],displays:[]});
    let data = await call({action:"read"});
    if (!active()) return;
    let draft, at=0, dirty=false, busy=false;
    const node = (tag,text,id) => {
      const el=document.createElement(tag);
      if (text != null) el.textContent=text;
      if (id) el.id="paper-"+id;
      return el;
    };
    const group = (style,...children) => {
      const box=node("div");
      box.className=style;
      box.append(...children);
      return box;
    };
    const field = (caption,id,value="",update,tag="input") => {
      const label=node("label",caption);
      const input=node(tag,null,id);
      label.append(input);
      input.value=value;
      if (update) input.oninput=()=>{update(input.value);change();};
      return label;
    };
    const get = id => root.querySelector("#paper-"+id);
    const button = (text,fn,id,disabled=false) => {
      const btn=node("button",text,id);
      btn.type="button";
      btn.onclick=fn;
      btn.disabled=disabled;
      return btn;
    };
    const select = (id,caption,items) => {
      const el=node("select",null,id);
      el.setAttribute("aria-label",caption);
      for (const [key,title] of items) el.add(new Option(title,key));
      return el;
    };
    const status=node("p");
    status.setAttribute("role","status");
    const notice=(msg,error=false)=>{
      status.className=error?"lab-error":"lab-muted";
      status.textContent=msg;
    };
    const confirmLeave = () => !busy && (!dirty || window.confirm(tr("放弃尚未保存的稿件修改？","Discard unsaved changes?")));
    beforeLeave(confirmLeave);
    function change() {
      dirty=true;
      get("facets").hidden=true;
      get("export").disabled=true;
      get("recheck").disabled=true;
      notice(tr("尚未保存。保存后创建新版本并核对本会话的出版通知。",
        "Unsaved. Save a revision to check this session’s publication notices."));
    }
    async function sync(request) {
      if (busy) return;
      if(request.action==="save"&&draft.sections.some(s=>s.anchors?.some(a=>a.line<0))) {
        notice(tr("请先为位置不明确的引用重选正文。","Reattach ambiguous citations before saving."),true);
        return;
      }
      busy=true;
      root.inert=true;
      get("save").disabled=true;
      try {
        const result=await call(request);
        if (!active()) return;
        if (request.action==="read" && request.revision!==data.current?.revision) at=0;
        data=result;
        show();
        if (request.action==="export") notice(tr("导出至 ","Exported to ")+[result.path,result.csl_path,result.review_path].filter(Boolean).join(" · "));
      } catch(error) {
        if (active()) {
          notice(String(error),true);
          get("revision").value=data.current?.revision || "";
        }
      } finally {
        busy=false;
        root.inert=false;
        if (active()) get("save").disabled=false;
      }
    }
    const key = s => JSON.stringify([s.kind,s.version,s.digest,s.locator,s.label,s.url]);
    const noticeLabels={
      retraction:tr("撤稿通知","Retraction notice"),
      concern:tr("关注声明","Expression of concern"),
      correction:tr("更正通知","Correction"),
      notice:tr("出版变更","Publication update")
    };
    function publicationFlags(r){
      const url=r.url || (r.kind==="manual"?r.label.trim():"");
      const kinds=data.publication_notices?.[url];
      return Array.isArray(kinds)?kinds.map(k=>noticeLabels[k]).filter(Boolean):[];
    }
    function show(){
      dirty=false;
      draft=structuredClone(data.current?.draft) || {title:"",sections:[
        section(tr("摘要","Abstract")),section(tr("引言","Introduction")),section(tr("方法","Methods")),
        section(tr("结果","Results")),section(tr("讨论","Discussion"))]};
      const rev=data.current?.revision;
      const versions=select("revision",tr("版本","Revision"),data.versions.map(v=>[v.revision,"v"+v.revision+" · "+v.created]));
      versions.value=rev || "";
      versions.disabled=!rev;
      versions.onchange=()=>{
        if (confirmLeave()) sync({action:"read",revision:Number(versions.value)});
        else versions.value=rev;
      };
      const save=button(tr("保存新版本","Save revision"),()=>sync({action:"save",revision:data.versions[0]?.revision||0,base:rev||null,draft}),"save");
      save.className="lab-primary";
      const title=field(tr("论文标题","Paper title"),"title",draft.title,v=>draft.title=v);
      const bar=group("lab-row",versions,save,
        button(tr("重新核对来源","Recheck sources"),()=>sync({action:"read",revision:rev}),"recheck",!rev),
        button(tr("导出 Markdown、CSL 与待核清单","Export Markdown, CSL and review notes"),()=>sync({action:"export",revision:rev}),"export",!rev));
      notice(rev ? "v"+rev+" · SHA-256 "+data.current.digest : tr("每个项目保存一篇稿件。","One manuscript per project."));
      root.className="lab-page lab-stack";
      root.replaceChildren(bar,status,facetChecklist(),node("details",null,"audit"),title,group("paper-grid"));
      edit();
    }
    function outputName(s) {
      return [s.language==="python"?"Python":"R","v"+s.revision,"["+s.count+"]",
        s.part==="png"?tr("图片","Image"):tr("文本表","Text table"),s.cell_id.slice(0,8)].join(" · ");
    }
    function renderOutput({selection:s,content}) {
      const box=group("lab-stack paper-output",node("small",outputName(s)+" · "+s.cell_id+" · SHA-256 "+s.sha256));
      if(s.part==="png") {
        const image=node("img");
        image.alt=outputName(s);
        image.loading="lazy";
        image.src="data:image/png;base64,"+content;
        box.append(image);
      } else box.append(node("pre",content));
      return box;
    }
    function notebookPicker(section) {
      const panel=group("lab-stack");
      const request=async (query,render)=>{
        if(busy)return;
        busy=root.inert=true;
        try {
          const result=await call(query);
          if(active()&&panel.isConnected)render(result);
        } catch(error) {
          if(active()) notice(String(error),true);
        } finally {
          busy=root.inert=false;
        }
      };
      const load=button(tr("从笔记选择输出","Choose notebook output"),()=>request({action:"notebook"},list=>{
        if(!list.length) {
          panel.replaceChildren(node("p",tr("本会话没有成功且未过期的输出。","No current successful results in this session.")));
          return;
        }
        const choices=select("output",tr("笔记输出","Notebook output"),list.map((s,i)=>[i,outputName(s)]));
        const preview=group("lab-stack");
        choices.onchange=()=>preview.replaceChildren();
        panel.replaceChildren(group("lab-row",choices,button(tr("预览输出","Preview output"),()=>
          request({action:"preview_output",selection:list[choices.value]},output=>{
            preview.replaceChildren(renderOutput(output),
              node("small",tr("此输出会保存到项目稿件、导出文件及含稿件的移交包。请检查敏感内容。不会附带代码或其他输出。",
                "Only this part is saved with the project manuscript, exports and transfers. Check for sensitive content.")),
              field(tr("快照题注","Snapshot caption"),"output-caption"),
              button(tr("引用此输出","Cite this output"),()=>{
                const caption=get("output-caption").value.trim();
                if(!caption) return notice(tr("请为输出填写题注。","Enter a caption for this output."),true);
                section.displays.push({kind:output.selection.part==="png"?"figure":"table",caption,source:null,output});
                change();edit();
              },"cite-output"));
          }),"preview-output")),preview);
      }),"choose-output");
      return group("lab-stack",load,panel);
    }
    function facetChecklist() {
      const box=node("details",null,"facets");
      const reports=draft.checklists||[];
      box.hidden=!reports.length;
      if(!reports.length) return box;
      const list=group("lab-stack");
      let total=0,missing=0;
      for(const {version,facets} of reports) {
        list.append(node("strong",tr("检索档案 v","Search archive v")+version));
        for(const f of facets) {
          total++;
          const n=f.source_ids.length;
          const pending=f.failed_indexes||f.pending_indexes||(!n&&f.more_pages);
          if(pending) missing++;
          const state=pending?tr("待补查","Incomplete"):n?tr("已命中","Matched"):tr("未检出","No matches");
          const text=[f.question,state,tr("命中 ","Hits ")+n,
            f.failed_indexes?tr("失败库数 ","Failed indexes ")+f.failed_indexes:null,
            f.pending_indexes?tr("待查库数 ","Pending indexes ")+f.pending_indexes:null,
            f.more_pages?tr("尚有分页","More pages available"):null];
          const row=node("p",text.filter(Boolean).join(" · "));
          if(pending) row.className="lab-error";
          list.append(row);
        }
      }
      box.className="lab-panel";
      box.open=missing>0;
      box.append(node("summary",tr("分题检索清单 · 未完成 ","Search checklist · incomplete ")+missing+"/"+total),list);
      if(missing) list.append(node("p",tr("在原检索回执继续检索，优先补查失败页。引用补查后的新版档案并另存稿件，旧版清单会保留。",
        "Continue from the original search to retry failed pages. Cite the updated archive and save a revision to keep both snapshots.")));
      return box;
    }
    // A deleted duplicate cannot be identified by the fact that the other
    // occurrence is now unique. Keep ambiguity until explicit reattachment.
    const ambiguous=new WeakSet();
    // Offsets persisted with a citation are Unicode code points, not DOM UTF-16 offsets.
    function relocate(s,text) {
      if(!s.anchors?.length||text===s.text) return;
      const previous=s.text.split("\n"),lines=text.split("\n");
      for(const a of s.anchors) {
        if(ambiguous.has(a)) continue;
        const old=previous[a.line];
        let line=old==null?-1:lines.indexOf(old);
        if(line>=0&&lines.lastIndexOf(old)===line&&previous.indexOf(old)===previous.lastIndexOf(old)) {
          a.line=line;
          continue;
        }
        const index=text.indexOf(a.context);
        if(s.text.indexOf(a.context)!==s.text.lastIndexOf(a.context)||index!==text.lastIndexOf(a.context)) {
          ambiguous.add(a);
          a.line=-1;
          continue;
        }
        if(index<0) {a.line=-1;continue;}
        const prefix=text.slice(0,index).split("\n");
        a.line=prefix.length-1;
        a.offset=Array.from(prefix.at(-1)).length;
      }
      const positions=new Map(),ids=new Map();
      for(const a of s.anchors) {
        if(a.line<0) continue;
        if(ids.has(a.paragraph)&&ids.get(a.paragraph)!==a.line) a.paragraph=crypto.randomUUID();
        if(positions.has(a.line)) a.paragraph=positions.get(a.line);
        ids.set(a.paragraph,a.line);
        positions.set(a.line,a.paragraph);
      }
    }
    function locator(s,refs,library) {
      const box=node("details");
      box.open=!!s.anchors?.length;
      const page=field(tr("证据页码","Evidence page"),"page");
      const quote=field(tr("证据原句","Source quotation"),"quote","",null,"textarea");
      const excerpt=node("p");
      excerpt.className="lab-muted";
      const body=group("lab-stack");
      const source=()=>data.sources[library.value];
      const passage=()=>data.passages?.[source()?.version+"/"+source()?.locator];
      function load() {
        const p=passage();
        page.firstElementChild.value=p?.page||"";
        quote.firstElementChild.value="";
        excerpt.textContent=p?.text||tr("没有档案摘录。手填的页码和原句将标为待核。","No archived excerpt. Manual locators will be flagged for review.");
        add.disabled=source()?.kind!=="literature";
      }
      function selection() {
        const text=get("text"),start=text.selectionStart,end=text.selectionEnd;
        const context=text.value.slice(start,end);
        if(!context.trim()||context.includes("\n")||Array.from(context).length>1000) {
          notice(tr("请在正文中手动选中同一段的一句文字，最多 1000 字。","Select up to 1,000 characters in one paragraph."),true);
          return;
        }
        const prefix=text.value.slice(0,start).split("\n"),line=prefix.length-1;
        const paragraph=s.anchors?.find(a=>a.line===line)?.paragraph||crypto.randomUUID();
        return {paragraph,line,offset:Array.from(prefix.at(-1)).length,context};
      }
      function refresh() {
        body.replaceChildren();
        for(const a of s.anchors||[]) {
          const item=node("span",(a.line<0?tr("位置不明确，请手选","Ambiguous, select again"):tr("段落 ","Paragraph ")+(a.line+1))+
            " · "+a.context+" → "+s.citations[a.citation].label+" · "+tr("第 ","p. ")+a.page+tr(" 页","")+" · "+a.quote);
          if(a.line<0) item.className="lab-error";
          body.append(group("lab-row",item,button(tr("重选正文位置","Reattach to selection"),()=>{
            const chosen=selection();
            if(chosen){ambiguous.delete(a);Object.assign(a,chosen);change();edit();}
          }),button(tr("移除定位","Remove locator"),()=>{
            s.anchors.splice(s.anchors.indexOf(a),1);change();edit();
          })));
        }
      }
      const add=button(tr("在所选句子后引用","Cite after selected text"),()=>{
        const chosen=selection(),r=source();
        if(!chosen||r?.kind!=="literature")return;
        const page=Number(get("page").value),quote=get("quote").value.trim();
        if(!Number.isInteger(page)||page<1||page>100000||!quote||Array.from(quote).length>1600) {
          notice(tr("请填写有效页码和 1–1600 字的原句。","Enter a valid page and 1–1,600 characters of source text."),true);return;
        }
        let citation=s.citations.findIndex(c=>key(c)===key(r));
        if(citation<0) citation=s.citations.push(r)-1;
        const p=passage(),anchor={...chosen,page,quote,citation};
        if(p?.page===page&&p.text?.includes(quote)&&p.bounds) anchor.bounds=p.bounds;
        (s.anchors??=[]).push(anchor);
        change();edit();
      },"add-locator");
      library.onchange=load;
      load();refresh();
      box.append(node("summary",tr("句级引用与页码","Inline citations and pages")),
        group("lab-stack",node("p",tr("选择上方文献和正文中的一句，填写证据页码与引句。每行视为一段。",
          "Choose a record above and select a sentence in the text. Enter its evidence page and quote. Each line is a paragraph.")),excerpt,page,quote,add,body));
      refs.append(box);
      return refresh;
    }
    function edit(){
      const s=draft.sections[at];
      const outline=group("lab-stack",node("h3",tr("大纲","Outline")));
      draft.sections.forEach((part,i)=>{
        const btn=button((i+1)+". "+part.heading,()=>{at=i;edit();});
        btn.setAttribute("aria-pressed",String(i===at));
        outline.append(btn);
      });
      const move = offset=>{
        draft.sections.splice(at,1);
        at+=offset;
        draft.sections.splice(at,0,s);
        change(); edit();
      };
      outline.append(button(tr("新增章节","Add section"),()=>{
        at=draft.sections.push(section(tr("新章节","New section")))-1;
        change();edit();
      },"new",draft.sections.length>=100));
      const actions=group("lab-row",
        button(tr("上移","Move up"),()=>move(-1),"up",!at),
        button(tr("下移","Move down"),()=>move(1),"down",at===draft.sections.length-1),
        button(tr("删除章节","Remove section"),()=>{
          if (!window.confirm(tr("删除本章及其引用和图表？","Remove this section, citations and captions?"))) return;
          draft.sections.splice(at,1); at=Math.max(0,at-1);change();edit();
        },"delete",draft.sections.length===1));
      const editor=group("lab-panel lab-stack",actions,
        field(tr("章节标题","Heading"),"heading",s.heading,v=>{
          s.heading=v;outline.children[at+1].textContent=(at+1)+". "+v;
        }),
        field(tr("正文","Text"),"text",s.text,v=>{
          const changed=Boolean(s.text.trim())!==Boolean(v.trim());
          relocate(s,v);
          s.text=v;
          refreshAnchors();
          if (changed) auditSources(known);
        },"textarea"));
      editor.querySelector("textarea").rows=9;
      const numbers=new Map(), known=new Set([...data.sources,...(data.additional_sources||[])].map(key));
      auditSources(known);
      const ref=r=>{
        const id=known.has(key(r))&&/^https:\/\/(doi\.org\/10\.|pubmed\.ncbi\.nlm\.nih\.gov\/\d+)/.test(r.url)?r.url.toLowerCase():key(r);
        if (!numbers.has(id)) numbers.set(id,numbers.size+1);
        const flag=r.kind==="manual" ? tr("手工录入","Manual") :
          known.has(key(r)) ? "v"+r.version : tr("待核对","Unmatched");
        return ["["+numbers.get(id)+"] "+r.label,flag+" "+(r.url||r.locator),...publicationFlags(r)].join(" · ");
      };
      const refs=group("lab-stack",node("h4",tr("章节引用","Section citations")));
      const figures=group("lab-stack",node("h4",tr("图表题注","Captions")));
      const entry=(text,list,i)=>group("lab-row",node("span",text),
        button(tr("移除","Remove"),()=>{
          if(list===s.citations&&s.anchors){
            s.anchors=s.anchors.filter(a=>a.citation!==i);
            s.anchors.forEach(a=>{if(a.citation>i)a.citation--;});
          }
          list.splice(i,1);change();edit();
        }));
      let fig=0,tab=0;
      for (const part of draft.sections){
        [...(part.anchors||[])].sort((a,b)=>a.line-b.line||a.offset+Array.from(a.context).length-b.offset-Array.from(b.context).length)
          .forEach(a=>ref(part.citations[a.citation]));
        part.citations.forEach((r,i)=>{
          const label=ref(r);
          if (part===s) refs.append(entry(label,part.citations,i));
        });
        part.displays.forEach((item,i)=>{
          const label=(item.kind==="figure"?tr("图 ","Fig. ")+(++fig):tr("表 ","Table ")+(++tab))+
            " · "+item.caption+(item.output?" · "+tr("笔记快照","Notebook snapshot"):item.source?" "+ref(item.source):tr(" · 未关联产物"," · No artifact"));
          if (part===s) {
            figures.append(entry(label,part.displays,i));
            if(item.output)figures.append(renderOutput(item.output));
          }
        });
      }
      const choices=data.sources.map((r,i)=>[i,"v"+r.version+" · "+r.label+" "+(r.url||r.locator)]);
      const library=select("source",tr("项目档案","Project archive"),choices);
      const add=r=>{
        if (!s.citations.some(c=>key(r)===key(c))) {s.citations.push(r);change();edit();}
      };
      refs.append(group("lab-row",library,button(tr("引用档案","Cite record"),()=>add(data.sources[library.value]),"add-source",!choices.length)),
        group("lab-row",field(tr("手工书目或 DOI","Manual citation or DOI"),"manual"),
          button(tr("加入引用","Add citation"),()=>{
            const label=get("manual").value.trim();
            if (label) add({label,url:"",kind:"manual",version:0,digest:"",locator:""});
          })));
      const refreshAnchors=locator(s,refs,library);
      const kind=select("type",tr("类型","Type"),[["figure",tr("图","Figure")],["table",tr("表","Table")]]);
      const link=select("link",tr("关联产物","Artifact"),[["",tr("可选关联实验产物","Optional artifact")],
        ...choices.filter(([i])=>data.sources[i].kind==="analysis")]);
      figures.append(group("lab-row",kind,link),field(tr("题注","Caption"),"caption"),
        button(tr("加入图表","Add caption"),()=>{
          const caption=get("caption").value.trim();
          if (!caption) return;
          s.displays.push({kind:kind.value,caption,source:data.sources[link.value]||null});
          change();edit();
        },"add-display"));
      editor.append(refs,figures,notebookPicker(s));
      root.querySelector(".paper-grid").replaceChildren(outline,editor);
    }
    function auditSources(known){
      const audit=get("audit");
      const gaps=group("lab-stack");
      let total=0, located=0, alerted=0;
      draft.sections.forEach((part,i)=>{
        const issues=[];
        const refs=[...part.citations,...part.displays.filter(d=>!d.output).map(d=>d.source)];
        located+=part.displays.filter(d=>d.output).length;
        total+=part.citations.length+part.displays.length;
        if (!part.citations.length && part.text.trim()) issues.push(tr("正文无引用","Text uncited"));
        let manual=0, unmatched=0, unlinked=0;
        const alerts=new Set();
        for (const r of refs) {
          const flags=r?publicationFlags(r):[];
          if (flags.length) alerted++;
          flags.forEach(flag=>alerts.add(flag));
          if (!r) unlinked++;
          else if (r.kind==="manual") manual++;
          else if (!known.has(key(r))) unmatched++;
          else located++;
        }
        issues.push(...alerts);
        if (manual) issues.push(tr("手工引用 ","Manual citations ")+manual);
        if (unmatched) issues.push(tr("档案待核对 ","Unmatched records ")+unmatched);
        if (unlinked) issues.push(tr("图表未关联产物 ","Missing artifacts ")+unlinked);
        if (!issues.length) return;
        const jump=button(tr("第 ","§ ")+(i+1)+tr(" 章 · "," · ")+issues.join(" · "),()=>{
          at=i;
          edit();
          const target=get(!part.citations.length && part.text.trim()?"text":unmatched||manual||alerts.size?"source":"link");
          target.focus();
          target.scrollIntoView({block:"nearest"});
        });
        jump.dataset.section=i+1;
        gaps.append(jump);
      });
      const summary=node("summary",tr("定稿检查 · 来源已定位 ","Preflight · Located ")+located+"/"+total+
        tr(" · 待核对章节 "," · Sections to review ")+gaps.childElementCount);
      if (data.publication_notices===null) {
        summary.append(tr(" · 出版通知暂不可用"," · Publication notices unavailable"));
      } else if (alerted) {
        summary.append(tr(" · 有出版通知的引用 "," · Citations with publication notices ")+alerted);
      }
      if (data.publication_notices===null || alerted) summary.className="lab-error";
      const help=node("p",tr("按引用和图表出现次数统计。定位核对档案和笔记快照，结论和手工书目仍需人工确认。",
        "Counts citation and display occurrences. Check claims and manual references separately."));
      help.append(tr("出版通知仅来自本会话的本地订阅记录。请在「科研动态订阅」核对原始通知。",
        " Only locally saved notices from this session are checked. Verify them in Research subscriptions."));
      help.className="lab-muted";
      audit.replaceChildren(summary,help,gaps);
    }
    show();
  },
});
