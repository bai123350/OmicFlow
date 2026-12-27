"use strict";

(() => {
  function node(tag, text, english) {
    const item = document.createElement(tag);
    item.textContent = text;
    if (english) item.dataset.en = english;
    else item.translate = false;
    return item;
  }

  // A recorded sentence can span citation buttons and inline emphasis. Match
  // it within one rendered paragraph, then make its text portions clickable
  // while preserving source links, formatting, and a single keyboard stop.
  function linkSentence(prose, text, details) {
    const rendered = window.KagentAnswerMarkup.render(text).textContent.trim();
    if (!rendered) return;
    const blocks = [...prose.querySelectorAll("p,li,td,th,h1,h2,h3,h4,h5,h6")].filter(block =>
      !block.querySelector("li,p") && block.textContent.includes(rendered));
    if (blocks.length !== 1) return;
    const block = blocks[0];
    const offset = block.textContent.indexOf(rendered);
    if (block.textContent.lastIndexOf(rendered) !== offset) return;
    const walker = document.createTreeWalker(block, NodeFilter.SHOW_TEXT);
    const parts = [];
    let position = 0;
    while (walker.nextNode()) {
      const part = walker.currentNode;
      const start = Math.max(0, offset - position);
      const end = Math.min(part.length, offset + rendered.length - position);
      if (end > start && !part.parentElement.closest("a,button,code") && /[\p{L}\p{N}]/u.test(part.data.slice(start, end))) {
        parts.push({part, start, end});
      }
      position += part.length;
    }
    for (const [index, {part, start, end}] of parts.entries()) {
      const jump = node("button", part.data.slice(start, end));
      jump.className = "claim-jump";
      jump.type = "button";
      jump.tabIndex = index === 0 ? 0 : -1;
      jump.title = window.KagentLocale.text("查看结论依据", "Review claim evidence");
      jump.setAttribute("aria-label", jump.title + " · " + rendered);
      jump.onclick = () => {
        details.open = true;
        details.querySelector("summary").focus();
      };
      part.replaceWith(part.data.slice(0, start), jump, part.data.slice(end));
    }
  }

  function sourceCard(source, entry, sourceLink) {
    const {relation, quote, condition} = entry;
    const support = relation === "supports";
    const card = document.createElement("section");
    card.className = "claim-source";
    card.append(support ? node("strong", "支持证据", "Supporting evidence") : node("strong", "相反证据", "Contrary evidence"), sourceLink);
    const abstract = source.level === "abstract";
    const meta = document.createElement("div");
    meta.className = "claim-source-meta";
    meta.append(abstract ? node("span", "摘要", "Abstract") : node("span", "全文节选", "Full-text excerpt"));
    if (source.truncated) meta.append(node("span", "已截短", "Truncated"));
    if (Number.isSafeInteger(source.page) && source.page > 0) {
      meta.append(node("span", `第 ${source.page} 页`, `Page ${source.page}`));
    }
    const applicable = document.createElement("p");
    applicable.className = "claim-conditions";
    applicable.append(node("strong", "来源条件", "Source conditions"), " ",
      typeof condition === "string" && condition.trim() && source.text.includes(condition)
        ? node("span", condition) : node("span", "未提取", "Not available"));
    card.append(meta, node("blockquote", quote), applicable);
    return card;
  }

  function flags(status) {
    const notes = [];
    if (status.atoms?.some(a => !a.matched_entries.length))
      notes.push(["部分分句缺少证据","Some clauses lack evidence"]);
    if (status.missing_source_ids.length) notes.push(["缺少结果证据","Missing passages"]);
    else if (!status.supporting_source_ids.length) notes.push(["缺少支持性原文","No supporting passage"]);
    if (status.contrary_source_ids.length) notes.push(["有相反证据标注","Counterevidence flagged"]);
    if (status.truncated_source_ids.length) notes.push(["原文已截断","Truncated material"]);
    return notes;
  }

  // Group adjacent clauses for this reading only. The archived coverage and
  // individual bindings stay visible even when a reader disagrees with a split.
  function clauses(claim, atoms) {
    const panel = document.createElement("section");
    panel.className = "claim-atoms";
    const count = atoms.filter(a => a.matched_entries.length).length;
    const fraction = count + "/" + atoms.length;
    panel.append(node("strong", "分句原文覆盖 " + fraction, "Passages located " + fraction),
      node("p", "仅核对摘录位置。支持或反对是模型标注，需人工核实。合并只影响本次查看，保留原始缺口。",
        "Passages located only. Check model labels manually. Grouping affects this view and preserves gaps."));
    const list = document.createElement("ol");
    let cursor = 0;
    const positions = atoms.map(({text}) => {
      const start = claim.text.indexOf(text, cursor);
      cursor = start + text.length;
      return {start, end:cursor};
    });
    const groups = atoms.map((_, i) => [i]);
    function draw(focusIndex) {
      list.replaceChildren();
      for (const [i, group] of groups.entries()) {
        const item = document.createElement("li");
        item.tabIndex = -1;
        const {start} = positions[group[0]];
        const {end} = positions[group[group.length - 1]];
        const joined = claim.text.slice(start, end);
        item.append(node("strong", group.every(n => joined.includes(atoms[n].text))
          ? joined : group.map(n => atoms[n].text).join(" · ")));
        for (const n of group) {
          const entries = atoms[n].matched_entries.map(j => claim.evidence[j]);
          const refs = [...new Set(entries.map(e => "[" + e.source_id + "]"))].join(" ");
          const marker = (n + 1) + " · ";
          const note = !entries.length
            ? node("div", marker + "缺少证据", marker + "Missing evidence")
            : node("div", marker + "已定位原文 " + refs, marker + "Passage located " + refs);
          if (!entries.length) note.className = "claim-gap";
          if (entries.some(e => e.relation === "contradicts"))
            note.append(node("span", " · 有相反证据标注", " · Counterevidence flagged"));
          item.append(note);
        }
        function edit(zh, en, change) {
          const action = node("button", zh, en);
          action.type = "button";
          action.onclick = () => { change(); draw(i); };
          item.append(action);
        }
        if (i + 1 < groups.length)
          edit("与下一项合并", "Group with next", () => group.push(...groups.splice(i + 1, 1)[0]));
        if (group.length > 1)
          edit("拆开本组", "Ungroup", () => groups.splice(i, 1, ...group.map(n => [n])));
        list.append(item);
      }
      if (focusIndex !== undefined) list.children[focusIndex].focus();
    }
    panel.append(list);
    draw();
    return panel;
  }

  // Present the limits before the model's prose, even when a claim failed to
  // produce a review row or the entire bibliography is all that was retained.
  function notice(turn, projectPath) {
    const assessment = turn.claim_assessment;
    if (!assessment || (turn.desk_literature?.project ?? null) !== (projectPath ?? null)) return null;
    const notes = new Map();
    for (const status of assessment.claims) {
      for (const [zh, en] of flags(status)) notes.set(zh, en);
    }
    if (assessment.uncovered) notes.set("部分正文缺少逐句核对记录","Some text has no claim review");
    const notice = notes.size
      ? node("p","待核实的综述草稿 · " + [...notes.keys()].join(" · "),
        "Unverified draft · " + [...notes.values()].join(" · "))
      : node("p","已定位引文，尚未证实解释。","Passages located. Interpretation not verified.");
    notice.className = "claim-notice";
    if (notes.size) notice.dataset.limited = "";
    return notice;
  }

  function render(turn, projectPath, bib, prose, citation) {
    const tool = turn.research_tool;
    const receipt = tool?.source_evidence;
    if (turn.action !== "research" || !Array.isArray(receipt?.claims) || receipt.project !== projectPath ||
        !Array.isArray(receipt.sources) || !bib) return null;
    if ((tool.pubmed_bibliography && tool.pubmed_bibliography.project !== projectPath) ||
        (typeof tool.continuation_project === "string" && tool.continuation_project !== projectPath)) return null;

    const records = new Map();
    for (const record of bib.records) records.set(record.number, records.has(record.number) ? null : record);
    const sources = new Map();
    for (const source of receipt.sources) {
      if (Number.isSafeInteger(source?.id)) sources.set(source.id, sources.has(source.id) ? null : source);
    }
    const reference = id => {
      const label = `[${id}] ${records.get(id).title}`;
      return citation?.(id, label) ?? node("span", label);
    };
    const review = document.createElement("section");
    review.className = "claim-review";
    review.append(node("h4", "逐条核对结论", "Review conclusions"));
    for (const [claimIndex, claim] of receipt.claims.entries()) {
      if (typeof claim?.text !== "string" || !claim.text.trim()) continue;
      const details = document.createElement("details");
      const status = turn.claim_assessment?.claims[claimIndex];
      if (status) {
        const notes = flags(status);
        if (notes.length) {
          const hint = node("p", notes.map(note => note[0]).join(" · "), notes.map(note => note[1]).join(" · "));
          hint.className = "claim-gap";
          review.append(hint);
        }
      }
      details.append(node("summary", claim.text));
      const conditions = document.createElement("p");
      conditions.className = "claim-conditions";
      conditions.append(node("strong", "适用条件", "Conditions"), " ",
        typeof claim.conditions === "string" && claim.conditions.trim()
          ? node("span", claim.conditions) : node("span", "未记录", "Unspecified"));
      details.append(conditions);
      if (status?.atoms?.length) details.append(clauses(claim, status.atoms));
      const grid = document.createElement("div");
      grid.className = "claim-sources";
      const gaps = new Set(status?.missing_source_ids ?? claim.missing_source_ids ?? []);
      for (const [index, entry] of (claim.evidence || []).entries()) {
        if (status && !status.matched_entries.includes(index)) continue;
        const id = entry?.source_id;
        const source = sources.get(id);
        if (!records.get(id) || !["supports", "contradicts"].includes(entry?.relation)) continue;
        if (!source || !["abstract", "fulltext_excerpt"].includes(source.level) ||
            typeof entry.quote !== "string" || !entry.quote.trim() || typeof source.text !== "string" || !source.text.includes(entry.quote)) {
          gaps.add(id);
          continue;
        }
        const card = sourceCard(source, entry, reference(id));
        const atomIndex = status?.atoms?.findIndex(a => a.matched_entries.includes(index));
        if (atomIndex >= 0) {
          const label = (atomIndex + 1) + " · " + status.atoms[atomIndex].text;
          card.prepend(node("div", label));
        }
        grid.append(card);
      }
      if (grid.childElementCount) details.append(grid);
      else details.append(node("p", "缺少可核对的原文依据。", "No verifiable source passage is available."));
      for (const id of gaps) {
        const record = records.get(id);
        if (!record) continue;
        const gap = document.createElement("p");
        gap.className = "claim-gap";
        gap.append(reference(id), " ",
          sources.get(id)?.level === "bibliography"
            ? node("span", "仅有题录，缺少结果证据。", "Bibliographic record only. No evidence of results.")
            : node("span", "缺少可核对的原文。", "No passage to verify."));
        details.append(gap);
      }
      window.KagentClaimCheck.attach(details, turn, projectPath, claimIndex, claim.text);
      review.append(details);
      linkSentence(prose, claim.text, details);
    }
    return review.querySelector("details") ? review : null;
  }

  window.KagentClaimReview = {render,notice};
})();
