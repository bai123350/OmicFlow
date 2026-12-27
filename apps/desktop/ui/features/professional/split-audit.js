"use strict";

(() => {
  // Never transfer row keys or entity maps. Work on the user's explicitly selected files.
  const limit=4*1024*1024;
  const messages={
    csv:["CSV 格式无效或超限","Malformed CSV or size limit exceeded"],
    fields:["缺少 sample_id 或 split","Missing sample_id or split"],
    empty:["空折或训练、测试集为空","Empty fold or missing train/test set"],
    entity:["缺少实体列或实体为空","Missing entity_id column or value"],
    mismatch:["划分与样本清单的样本键或实体不一致","Split and manifest keys or entities disagree"],
    duplicate:["样本键重复","Duplicate sample keys"],
    labels:["只接受 train、test、gap","Expected train, test or gap"],
    overlap:["实体跨训练与测试组","An entity occurs in both groups"],
    unseen:["测试实体没有训练历史","Test entity has no training history"],
    clock:["需要含明确时区的有效时间戳","Valid timestamps with explicit time zones required"],
    order:["训练截止时间未早于首次预测","Training did not finish before the first prediction"],
    feature:["存在预测后才可用的特征","Some features were unavailable at prediction time"],
    gap:["训练与测试间隔不足","Insufficient gap between training and testing"],
    config:["请预设非负整数间隔","Set a non-negative integer gap"],
    file:["请选择两份 UTF-8 CSV 文件","Choose two UTF-8 CSV files"],
  };
  const valid=s=>typeof s==="string" && s.length>0 && s===s.trim() && s.length<=256 && !/[\u0000-\u001f\u007f]/u.test(s);
  function csv(text) {
    const lines=text.replace(/^\uFEFF/,"").replace(/\r\n/g,"\n").replace(/\n$/,"").split("\n");
    if (text.length>limit||lines.length>100001) throw Error("csv");
    function row(line){
      // Keys and timestamps cannot contain line breaks. Support quoted commas and doubled quotes.
      const fields=[];
      let position=0;
      const match=/(?:"((?:[^"]|"")*)"|([^",]*))(,|$)/y;
      do {
        match.lastIndex=position;
        const part=match.exec(line);
        if (!part || fields.length>=20) throw Error("csv");
        fields.push(part[1]===undefined?part[2]:part[1].replace(/""/g,'"'));
        if (!part[3]) break;
        position=match.lastIndex;
      } while(position<=line.length);
      return fields;
    }
    const header=row(lines.shift());
    if(new Set(header).size!==header.length || !header.every(valid)) throw Error("csv");
    return {header,rows:lines.map(line=>{
      const values=row(line);
      if(values.length!==header.length) throw Error("csv");
      return Object.fromEntries(header.map((name,i)=>[name,values[i]]));
    })};
  }
  function timestamp(value){
    // Date.parse alone accepts calendar rollover and local-time defaults.
    const parts=/^(\d{4}-\d\d-\d\d)T(?:[01]\d|2[0-3]):[0-5]\d:[0-5]\d(?:\.\d{1,3})?(Z|[+-](?:[01]\d|2[0-3]):[0-5]\d)$/.exec(value);
    if(!parts||parts[2]==="-00:00") return NaN;
    const date=new Date(parts[1]+"T00:00:00Z");
    return Number.isFinite(+date)&&date.toISOString().slice(0,10)===parts[1]?Date.parse(value):NaN;
  }
  function temporal(rows,unit,minimum,issues){
    const observations=rows.map(({sample,split})=>({
      split,time:timestamp(sample.event_time),feature:timestamp(sample.feature_time),
      predict:timestamp(sample.prediction_time??sample.event_time)
    }));
    if(observations.some(r=>!Number.isFinite(r.time) || (r.split!=="gap" &&
        (!Number.isFinite(r.feature)||!Number.isFinite(r.predict)||r.predict>r.time)))) {
      issues.add("clock");
      return null;
    }
    let end=-Infinity,start=Infinity;
    for(const r of observations) {
      if(r.split==="train") end=Math.max(end,r.time);
      if(r.split==="test") start=Math.min(start,r.predict);
      if(r.split!=="gap"&&r.feature>r.predict) issues.add("feature");
    }
    if(end>=start) {issues.add("order");return null;}
    const gap=unit==="rows"?observations.filter(r=>r.split==="gap" && end<r.time&&r.time<start).length:
      (start-end)/86400000;
    if(gap<minimum) issues.add("gap");
    return gap;
  }
  function audit(splitText,manifestText,{mode,minimum=0,unit="rows"}){
    if(!["entity","future"].includes(mode) || !["days","rows"].includes(unit) ||
      !Number.isSafeInteger(minimum) || minimum<0) throw Error("config");
    const splits=csv(splitText),manifest=csv(manifestText);
    if(!splits.header.includes("sample_id") || !splits.header.includes("split") ||
       !manifest.header.includes("sample_id")) throw Error("fields");
    if(!manifest.header.includes("entity_id")) throw Error("entity");
    const samples=new Map(),groups=new Map();
    for(const row of manifest.rows){
      if(!valid(row.sample_id))throw Error("mismatch");
      if(!valid(row.entity_id))throw Error("entity");
      if(samples.has(row.sample_id))throw Error("duplicate");
      samples.set(row.sample_id,row);
    }
    if(!samples.size || !splits.rows.length)throw Error("empty");
    for(const row of splits.rows){
      const name=row.fold??"1";
      if(!valid(name))throw Error("empty");
      if(!groups.has(name))groups.set(name,[]);
      if(groups.size>1000)throw Error("csv");
      groups.get(name).push(row);
    }
    return [...groups].map(([name,rows])=>{
      const issues=new Set(),seen=new Set(),train=new Set(),test=new Set(),joined=[];
      let repeated=0;
      for(const row of rows){
        if(seen.has(row.sample_id))repeated++;
        seen.add(row.sample_id);
        if(!["train","test","gap"].includes(row.split)){issues.add("labels");continue;}
        const sample=samples.get(row.sample_id);
        if(!sample || (row.entity_id!==undefined && row.entity_id!==sample.entity_id)){
          issues.add("mismatch");continue;
        }
        joined.push({sample,split:row.split});
        if(row.split==="train")train.add(sample.entity_id);
        if(row.split==="test")test.add(sample.entity_id);
      }
      if(repeated)issues.add("duplicate");
      if(seen.size!==samples.size)issues.add("mismatch");
      if(!train.size||!test.size)issues.add("empty");
      const overlap=[...test].filter(id=>train.has(id)).length;
      let gap=null;
      if(!issues.size){
        if(mode==="entity"&&overlap)issues.add("overlap");
        if(mode==="future"){
          if(overlap!==test.size)issues.add("unseen");
          gap=temporal(joined,unit,minimum,issues);
        }
      }
      const status= !issues.size?"pass":[...issues].some(k=>["overlap","duplicate","order","feature","gap"].includes(k))?"fail":"pending";
      return {name,status,repeated,overlap,gap,issues:[...issues]};
    });
  }

  if(typeof module==="object" && module.exports){module.exports={audit};return;}
  window.OmicFlowLab.register({
    id:"split-audit",title:["划分审计","Split audit"],
    mount(root,{tr,active}){
      root.classList.add("lab-stack");
      function el(tag,text="",cls=""){
        const e=document.createElement(tag);e.textContent=text;e.className=cls;return e;
      }
      function field(name,label,tag="input"){
        const field=el("label",label),input=el(tag);
        input.name=name;field.append(input);root.append(field);return input;
      }
      root.append(el("h3",tr("按研究目的逐折检查","Check each fold against the study goal")),
        el("p",tr("仅在本机只读检查，不改划分。两份 UTF-8 CSV 各限 4 MiB、10 万行，按样本键连接。",
          "Read-only checks on this device. Two UTF-8 CSVs, each up to 4 MiB and 100,000 rows, joined by sample key."),"lab-muted"));
      const mode=field("mode",tr("研究目的","Goal"),"select");
      mode.add(new Option(tr("推广到新实体","Generalize to new entities"),"entity"));
      mode.add(new Option(tr("预测已有实体的未来","Forecast for known entities"),"future"));
      const split=field("split",tr("划分表 · sample_id,split，可附 fold 和 entity_id","Split · sample_id,split, optional fold and entity_id"));
      const manifest=field("manifest",tr("样本清单 · sample_id,entity_id","Manifest · sample_id,entity_id"));
      for(const input of [split,manifest]){input.type="file";input.accept=".csv";}
      root.append(el("p",tr("每折须完整覆盖清单，split 填 train、test 或 gap。多折时同一键可以跨折出现。",
        "Cover the full manifest in each fold. Use train, test or gap. Keys may repeat across folds."),"lab-muted"));
      const help=el("p",tr("清单另需 event_time、feature_time，可附 prediction_time，默认在事件时预测。时间示例 2026-01-01T00:00:00Z。按全折训练截止与首次预测核对间隔，只计严格位于两者之间的 gap 行，1 天为 24 小时。",
        "Manifest also needs event_time and feature_time. Optional prediction_time defaults to event_time. Example 2026-01-01T00:00:00Z. Count gap rows strictly between training end and first prediction across the fold. A day is 24 hours."),"lab-muted");
      root.append(help);
      const minimum=field("minimum",tr("最小间隔","Minimum gap"));
      minimum.type="number";minimum.min="0";minimum.step="1";minimum.value="0";
      const unit=field("unit",tr("单位","Unit"),"select");
      unit.add(new Option(tr("记录条数","Rows"),"rows"));unit.add(new Option(tr("天数","Days"),"days"));
      const button=el("button",tr("检查所有折","Audit all folds"),"lab-primary"),results=el("div","","lab-stack");
      button.type="button";results.setAttribute("role","status");root.append(button,results);
      let version=0;
      function clear(){
        version++;results.replaceChildren();button.disabled=false;
        help.hidden=minimum.parentNode.hidden=unit.parentNode.hidden=mode.value!=="future";
      }
      root.addEventListener("input",clear);
      clear();
      async function read(input){
        const file=input.files[0];
        if(!file)throw Error("file");
        if(file.size>limit)throw Error("csv");
        return new TextDecoder("utf-8",{fatal:true}).decode(await file.arrayBuffer());
      }
      button.onclick=async()=>{
        clear();button.disabled=true;
        const request=version;
        try{
          const texts=await Promise.all([read(split),read(manifest)]);
          if(!active() || request!==version)return;
          const folds=audit(...texts,{mode:mode.value,unit:unit.value,minimum:mode.value==="future"?minimum.valueAsNumber:0});
          for(const fold of folds){
            const status={pass:tr("所列检查通过","Listed checks passed"),pending:tr("待核","Pending"),fail:tr("不通过","Failed")}[fold.status];
            const box=el("div","","lab-panel");box.dataset.status=fold.status;
            box.append(el("h4",tr("折 ","Fold ")+fold.name+" · "+status),
              el("p",tr("重复行键 ","Repeated keys ")+fold.repeated+tr(" · 跨组实体 "," · Shared entities ")+fold.overlap+
                (fold.gap===null?"":tr(" · 间隔 "," · Gap ")+Number(fold.gap.toFixed(8))+" "+unit.selectedOptions[0].text)));
            for(const issue of fold.issues)box.append(el("p",tr(...messages[issue]),"lab-error"));
            results.append(box);
          }
        }catch(error){
          if(active() && request===version)results.append(el("p",tr("待核 · ","Pending · ")+tr(...(messages[error.message]??messages.csv)),"lab-error"));
        }finally{if(active()&&request===version)button.disabled=false;}
      };
    }
  });
})();
