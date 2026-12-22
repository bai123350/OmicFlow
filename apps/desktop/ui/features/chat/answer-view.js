"use strict";

(() => {
  const bibliographyByTurn = new WeakMap();
  function element(tag, className, text = "") {
    const node = document.createElement(tag);
    node.className = className;
    node.textContent = text;
    return node;
  }

  // The desktop host appends its bibliography after the model's prose.
  // Only split a known receipt format followed by numbered records.
  function bibliography(lines) {
    let heading = -1;
    let fence = "";
    for (const [index, line] of lines.entries()) {
      const marker = /^ {0,3}(`{3,}|~{3,})(.*)$/u.exec(line);
      if (marker) {
        if (!fence) fence = marker[1];
        else if (marker[1].startsWith(fence) && !marker[2].trim()) fence = "";
      } else if (!fence && (line === "来源" || line === "Crossref 书目来源")) {
        heading = index;
      }
    }
    const direct = /^(?:PubMed 文献检索 · 共 |Crossref 书目检索 · )/u.test(lines[0]);
    if (heading < 0 && !direct) return null;
    const start = heading >= 0 ? heading + 1 : 1;
    const records = [];
    const footer = [];
    for (const line of lines.slice(start)) {
      if (line.startsWith("检索条件 · ") || footer.length) {
        footer.push(line);
        continue;
      }
      const title = heading >= 0 ? /^\[(\d+)\] (.+)$/u.exec(line) : /^(\d+)\. (.+)$/u.exec(line);
      if (title) {
        records.push({number:Number(title[1]), title:title[2], details:[]});
      } else if (line.trim()) {
        if (!records.length) return null;
        records.at(-1).details.push(line);
      }
    }
    if (!records.length || records.some(record => !record.details.length)) return null;
    return {intro:lines.slice(0, heading >= 0 ? heading : 1), heading:lines[heading] || "文献题录", records, footer};
  }

  function synthesisMaterials(records, entries) {
    if (!Array.isArray(entries) || !records.every((record, i) => record.number === i + 1)) return null;
    const levels = ["题录", "题录（未收录摘要）", "摘要", "全文节选", "目录元数据"];
    const materials = new Map();
    for (const entry of entries) {
      if (!entry || !Number.isSafeInteger(entry.id) || entry.id < 1 || entry.id > records.length ||
          materials.has(entry.id) || !levels.includes(entry.level) || typeof entry.text_truncated !== "boolean") return null;
      const label = entry.text_truncated ? (entry.level === "摘要" ? "摘要节选" : entry.level + "（已截短）") : entry.level;
      materials.set(entry.id, label);
    }
    return materials;
  }

  function readableIds(records, bibliography) {
    if (!bibliography || (bibliography.project !== null && typeof bibliography.project !== "string") ||
        !Array.isArray(bibliography.sources) || !records.every((record, i) => record.number === i + 1)) return null;
    const ids = new Set();
    for (const entry of bibliography.sources) {
      if (!entry || !Number.isSafeInteger(entry.id) || entry.id < 1 || entry.id > records.length || ids.has(entry.id) ||
          typeof entry.pmid !== "string" || !/^[1-9]\d{0,8}$/u.test(entry.pmid)) return null;
      ids.add(entry.id);
    }
    return ids;
  }

  function showProviders(targets, entries) {
    if (!Array.isArray(entries)) return;
    const names = {pubmed:"PubMed", openalex:"OpenAlex", crossref:"Crossref", "wisp-study":"WispStudy",
      arxiv:"arXiv", "open-library":"Open Library", datacite:"DataCite", zenodo:"Zenodo", figshare:"Figshare",
      dryad:"Dryad", geo:"NCBI GEO", doaj:"DOAJ", "nasa-ntrs":"NASA NTRS", "loc-archives":"Library of Congress"};
    const byId = new Map();
    for (const entry of entries) {
      const {id, providers} = entry || {};
      if (!Number.isSafeInteger(id) || id < 1 || !targets.get(id)) continue;
      byId.set(id, byId.has(id) || !Array.isArray(providers) ? [] : [...new Set(providers)]
        .filter(key => typeof key === "string" && Object.hasOwn(names, key)));
    }
    for (const [id, providers] of byId) {
      if (!providers.length) continue;
      const label = "检索来源 · " + providers.map(key => names[key]).join("、");
      targets.get(id).querySelector(".citation-title").after(element("span", "retrieval-providers", label));
    }
  }

  function sourceSection(bib, link, activity, readAbstract) {
    const section = element("section", "answer-sources");
    const targets = new Map();
    section.append(element("h4", "", bib.heading));
    const materials = synthesisMaterials(bib.records, activity?.synthesis_sources);
    const readable = readAbstract && readableIds(bib.records, activity?.pubmed_bibliography);
    if (materials) section.append(element("p", "synthesis-summary",
      `已收录 ${bib.records.length} 条来源，其中 ${materials.size} 条已送入本次综述。`));
    const list = document.createElement("ol");
    const previewCount = bib.heading === "文献题录" ? bib.records.length : 3;
    for (const [index, record] of bib.records.entries()) {
      const item = document.createElement("li");
      item.value = record.number;
      item.tabIndex = -1;
      item.hidden = index >= previewCount;
      item.append(element("div", "citation-title", record.title));
      if (materials) {
        const material = materials.get(record.number);
        const label = element("div", "synthesis-material", material ? "送入综述 · " + material : "仅收录");
        if (material) label.classList.add("synthesis-included");
        item.append(label);
      }
      // Old or malformed receipts can repeat a number. Leave ambiguous citations as text.
      targets.set(record.number, targets.has(record.number) ? null : item);
      const links = element("div", "answer-source-links");
      for (const line of record.details) {
        const control = link(line);
        if (control) links.append(control);
        else item.append(element("div", "answer-source-info", line));
      }
      if (readable?.has(record.number)) links.append(readAbstract(record.number, record.title));
      if (links.childElementCount) item.append(links);
      list.append(item);
    }
    showProviders(targets, activity?.source_providers);
    section.append(list);
    const omitted = bib.records.length - previewCount;
    const more = omitted > 0 ? element("p", "answer-source-more", "等") : null;
    if (more) section.append(more);
    if (bib.footer.length) section.append(element("p", "answer-source-info", bib.footer.join("\n")));
    const back = element("button", "citation-return", "返回引用处");
    back.type = "button";
    let revealed = null;
    function revealSource(item) {
      if (item === revealed) return;
      if (revealed) revealed.hidden = true;
      revealed = item?.hidden ? item : null;
      if (revealed) revealed.hidden = false;
      if (more) more.hidden = omitted === 1 && Boolean(revealed);
    }
    function citation(number, label, returnLabel = "返回引用处", openInSidebar) {
      const item = targets.get(number);
      if (!item) return null;
      const button = element("button", "citation-jump", label || "[" + number + "]");
      button.type = "button";
      button.title = "查看来源 " + number + " · " + item.querySelector(".citation-title").textContent;
      button.setAttribute("aria-label", label ? label + " · " + button.title : button.title);
      button.onclick = () => {
        if (openInSidebar?.(number, button)) {
          revealSource(null);
          back.remove();
          return;
        }
        revealSource(item);
        back.textContent = returnLabel;
        item.append(back);
        back.onclick = () => {
          revealSource(button.closest(".answer-sources li"));
          button.focus();
          back.remove();
        };
        item.focus();
      };
      return button;
    }
    // Only host-recorded edges may link bibliography items. Paper text remains literal.
    const shown = new Set();
    const relations = activity?.source_relations;
    for (const edge of Array.isArray(relations) ? relations : []) {
      const {seed, related, direction} = edge || {};
      const item = targets.get(related);
      if (!Number.isSafeInteger(seed) || !Number.isSafeInteger(related) || seed <= 0 || related <= 0 ||
          seed === related || !item || !targets.get(seed)) continue;
      if (direction !== "references" && direction !== "cited_by") continue;
      const key = `${seed}/${related}/${direction}`;
      if (shown.has(key)) continue;
      shown.add(key);
      const label = direction === "references" ? `来源 [${seed}] 的参考文献` : `引用了来源 [${seed}]`;
      const path = element("div", "answer-source-info citation-relation", "OpenAlex 发现途径 · ");
      path.append(citation(seed, label, `返回来源 [${related}]`));
      item.append(path);
    }
    function focusSource(number) {
      const item = targets.get(number);
      if (!item) return false;
      back.remove();
      revealSource(item);
      item.focus();
      return true;
    }
    return {section, citation, focusSource};
  }

  function openCitation(turn, number, button) {
    return window.KagentResearchSidebar?.showCitation(turn, number, {
      returnFocus() {
        const tools = window.KagentWorkspaceTools;
        if (tools.compact) tools.close({restoreFocus:false});
        if (button.isConnected) button.focus();
      },
    });
  }

  function render(turn, sourceControl, readAbstract, projectPath) {
    const body = element("div", "chat-body answer-content");
    const lines = turn.answer.replace(/\r\n?/gu, "\n").split("\n");
    // The host prepends this line when recording an ordinary model discussion.
    const hasDiscussionNote = turn.mode === "model" && turn.action === "discuss" &&
      lines[0] === "一般说明（本轮未读取主机数据）" && Boolean(lines[1]) &&
      (!turn.agent_run || turn.agent_run.stop_reason === "completed");
    if (hasDiscussionNote) lines.shift();
    if (turn.action === "research" && /^科研回答(?: · |$)/u.test(lines[0])) {
      body.append(element("div", "answer-provenance research-answer-heading", lines.shift()));
    }
    const notice = element("p", "doi-notice");
    notice.hidden = true;
    notice.setAttribute("role", "alert");
    const link = sourceControl && (line => sourceControl(line, notice));
    const bib = link && bibliography(lines);
    const cited = new Set();
    let activity = turn.action === "research" ? turn.research_tool : null;
    if (turn.action === "literature_search") {
      activity = {source_providers:turn.research_tool?.source_providers};
      if (turn.mode === "model" && bib?.heading === "Crossref 书目来源") {
        activity.synthesis_sources = turn.research_tool?.synthesis_sources;
      }
    }
    const sources = bib && sourceSection(bib, link, activity, readAbstract);
    if (bib) bibliographyByTurn.set(turn, {bib, cited, sourceControl, focusSource:sources.focusSource});
    const prose = element("div", "answer-prose");
    const assessment = window.KagentClaimReview.notice(turn, projectPath);
    if (assessment) body.append(assessment);
    if (turn.research_tool?.status === "no_results") prose.classList.add("research-answer-empty");
    const text = (bib ? bib.intro : lines).join("\n");
    if (turn.mode === "local" && !link) {
      // Ordinary filesystem and host reports can contain literal Markdown characters.
      prose.classList.add("answer-verbatim");
      prose.textContent = text;
    } else {
      const citation = sources && (number => {
        const control = sources.citation(number, undefined, undefined, (id, button) => openCitation(turn, id, button));
        if (control) cited.add(number);
        return control;
      });
      prose.append(window.KagentAnswerMarkup.render(text, link, citation));
    }
    if (prose.hasChildNodes()) body.append(prose);
    if (hasDiscussionNote) {
      const note = element("p", "answer-provenance", "本轮未读取主机数据");
      note.dataset.en = "This reply uses no host data.";
      body.append(note);
    }
    const review = window.KagentClaimReview.render(turn, projectPath, bib, prose, (id, label) => {
      const control = sources.citation(id, label, undefined, (number, button) => openCitation(turn, number, button));
      if (control) cited.add(id);
      return control;
    });
    if (review) body.append(review);
    if (sources) body.append(sources.section);
    if (link) body.append(notice);
    return body;
  }

  window.KagentAnswerView = {
    render,
    focusSource:(turn,number) => bibliographyByTurn.get(turn)?.focusSource(number) ?? false,
    sources:turn => bibliographyByTurn.get(turn)?.bib ?? null,
    citedSources:turn => bibliographyByTurn.get(turn)?.cited ?? new Set(),
    sourceControl:(turn, line, notice) => bibliographyByTurn.get(turn)?.sourceControl(line, notice) ?? null,
  };
})();
