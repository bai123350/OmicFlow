"use strict";

// No free-form model response enters a brief. Use the archived host assessment
// and actual result fields for both the desk and speech.
(() => {
  const tr = (zh,en) => window.KagentLocale.text(zh,en);
  // Mirror the host's 500-byte UTF-8 title limit, including character boundaries.
  function sameTitle(title, saved) {
    if (!saved || !title.startsWith(saved)) return false;
    const encoder = new TextEncoder();
    const size = encoder.encode(saved).length;
    if (size > 500) return false;
    if (title === saved) return true;
    const next = String.fromCodePoint(title.codePointAt(saved.length));
    return size + encoder.encode(next).length > 500;
  }
  function sources(v) {
    const data = v.data;
    if(v.kind==="discovery")return (data.papers||[]).map((p,i)=>{
      // The host downgrades inconsistent excerpts to bibliography, even if one hit has text.
      const passage=p.level==="abstract"&&p.sources?.find(s=>s.abstract?.text)?.abstract;
      return {id:i+1,title:p.title,urls:p.url?[p.url]:[],discovery:true,
        level:passage?tr("摘要","Abstract"):tr("题录","Bibliography"),
        text:passage?.text||null,truncated:!!passage?.truncated,
        origin:v.origin,session:v.session,version:v.id};
    });
    const saved = data.evidence?.sources || [];
    return (data.sources || saved).map(s => {
      const matches = saved.filter(x => x.id === s.id);
      const row = matches.length === 1 && matches[0].level === s.level &&
        sameTitle(s.title,matches[0].title) ? matches[0] : {};
      const level = {abstract:tr("摘要","Abstract"),fulltext_excerpt:tr("全文节选","Excerpt")}[s.level];
      return {id:s.id,title:s.title,urls:s.urls || [],page:row.page,level:level || tr("题录","Bibliography"),
        text:level ? row.text : null, truncated:!!row.truncated,origin:v.origin,session:v.session,version:v.id};
    });
  }
  function claims(v) {
    const data = v.data;
    return (data.evidence?.claims || []).map((claim,i) => {
      const status = data.assessment?.claims?.[i];
      const quotes = (status?.matched_entries || []).map(n => claim.evidence[n]).filter(Boolean);
      const gaps = [];
      if (!status || !status.supporting_source_ids.length || status.missing_source_ids.length)
        gaps.push(tr("缺少支持原句","Missing supporting text"));
      if (status?.atoms?.some(a => !a.matched_entries?.length))
        gaps.push(tr("部分分句缺少证据","Some clauses lack evidence"));
      if (status?.contrary_source_ids.length) gaps.push(tr("有相反证据","Conflicting evidence"));
      if (status?.truncated_source_ids.length) gaps.push(tr("原文有截断","Truncated material"));
      if (!quotes.length && !gaps.length) gaps.push(tr("无法定位","Unresolved"));
      return {text:claim.text,conditions:claim.conditions,gaps,quotes};
    });
  }
  function title(v) {
    return v.data.question || v.data.phenomenon || v.data.recipe?.name ||
      tr("课题记录","Study record");
  }
  function brief(v,onScore) {
    if (!v) return tr("还没有归档材料。可直接检索文献或运行已登记分析。","No archived evidence yet. Search the literature or run an analysis.");
    const d = v.data;
    if (d.damaged) return tr("内容校验失败，这一版不可用。","Integrity check failed. This version is unavailable.");
    if (d.hidden) return tr("这条记录包含凭据，已隐藏。","Record hidden because it contains credentials.");
    if (d.validation_warning) return d.validation_warning;
    if (["discovery","observation","validation","notice","briefing"].includes(v.kind))
      return d.summary || tr("没有可引用的简报。","No verifiable summary.");
    if (v.kind === "analysis") {
      const r = d.receipt;
      if (!r) return tr("已登记分析，尚无运行回执。","Registered. No receipt yet.");
      if (r.status === "unverified") return tr("回执未通过校验，暂不引用结果。","Receipt verification failed. No results quoted.");
      if (r.status !== "succeeded") return tr("分析状态为 ","Analysis status · ") + r.status;
      if (!r.input_sha256 || !r.script_sha256 || r.script_sha256 !== d.recipe?.script_sha256)
        return tr("缺少匹配的输入或代码指纹，暂不引用数值。","Input or script fingerprint missing or inconsistent.");
      const lock=d.recipe?.environment_lock;
      if(lock && (!lock.sha256||lock.sha256!==r.environment?.sha256))return tr("环境与锁不匹配，暂不引用结果。","Environment mismatch. Results withheld.");
      if(lock && r.comparison?.points?.length){
        const c=r.comparison,p=c.points[0];
        return tr("首项描述性比较 · ","Primary descriptive comparison · ")+p.feature+" · "+c.groups[1]+" − "+c.groups[0]+
          tr(" 的均值差为 "," mean difference ")+p.effect+" "+c.unit+tr("，标准误为 ",", standard error ")+p.se+
          tr("。仅代表这次运行。",". This run only.");
      }
      const values = Object.entries(r.metrics || {}).filter(([,value]) => Number.isFinite(value));
      if(values.length)onScore?.();
      return tr("本次运行完成。","Run completed. ") +
        values.slice(0,3).map(([k,value]) => k+" "+value).join(" · ") +
        tr(" 仅代表这次运行。"," · This run only.");
    }
    if (v.kind === "workflow") return tr("已归档 Agent 分工与回复，不能作为独立验证。","Agent messages archived. They are not independent verification.");
    if (v.kind === "hypothesis") return d.pending ? tr("尚无假设生成回执。","No hypothesis receipt yet.") : tr("这些是待验证的解释，尚无实验结论。","Proposed explanations awaiting validation.");
    if (d.status === "no_results") return tr("本次检索未命中。只能说明这次没有找到匹配项。","No results for this search. Other searches may differ.");
    if (d.status === "failed") return tr("本次检索未成功，请查看检索回执。","Search failed. See the search receipt.");
    if (d.status === "stopped") return tr("本次检索已停止，结果可能不完整。","Search stopped. Results may be incomplete.");
    const items = claims(v);
    const good = items.find(c => !c.gaps.length);
    const gaps = new Set(items.flatMap(c => c.gaps));
    if (d.assessment?.uncovered) gaps.add(tr("部分正文缺少逐句依据","Some sentences lack evidence"));
    let result = good ? tr("可回查引文的解读 · ","Interpretation with traceable quotations · ") + good.text :
      tr("归档来源 "+sources(v).length+" 项，尚无可完整定位的结论。",sources(v).length+" sources. No fully traceable conclusion yet.");
    if (good?.conditions) result += tr(" 解读中注明的条件 · "," Conditions in the interpretation · ") + good.conditions;
    if (gaps.size) result += " " + [...gaps].join(" · ");
    return result;
  }
  window.KagentStudyView = {sources,claims,brief,title};
})();
