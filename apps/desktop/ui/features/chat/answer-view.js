"use strict";

(() => {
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

  function sourceSection(bib, link) {
    const section = element("section", "answer-sources");
    section.append(element("h4", "", bib.heading));
    const list = document.createElement("ol");
    for (const record of bib.records) {
      const item = document.createElement("li");
      item.value = record.number;
      item.append(element("div", "citation-title", record.title));
      const links = element("div", "answer-source-links");
      for (const line of record.details) {
        const control = link(line);
        if (control) links.append(control);
        else item.append(element("div", "answer-source-info", line));
      }
      if (links.childElementCount) item.append(links);
      list.append(item);
    }
    section.append(list);
    if (bib.footer.length) section.append(element("p", "answer-source-info", bib.footer.join("\n")));
    return section;
  }

  function render(turn, sourceControl) {
    const body = element("div", "chat-body answer-content");
    const lines = turn.answer.replace(/\r\n?/gu, "\n").split("\n");
    if (turn.action === "research" && /^科研回答(?: · |$)/u.test(lines[0])) {
      body.append(element("div", "answer-provenance research-answer-heading", lines.shift()));
    }
    const notice = element("p", "doi-notice");
    notice.hidden = true;
    notice.setAttribute("role", "alert");
    const link = sourceControl && (line => sourceControl(line, notice));
    const bib = link && bibliography(lines);
    const prose = element("div", "answer-prose");
    const status = turn.research_tool?.status;
    if (status === "no_results") prose.classList.add("research-answer-empty");
    if (status === "failed") prose.classList.add("research-answer-error");
    const text = (bib ? bib.intro : lines).join("\n");
    if (turn.mode === "local" && !link) {
      // Ordinary filesystem and host reports can contain literal Markdown characters.
      prose.classList.add("answer-verbatim");
      prose.textContent = text;
    } else {
      prose.append(window.KagentAnswerMarkup.render(text, link));
    }
    if (prose.hasChildNodes()) body.append(prose);
    if (bib) body.append(sourceSection(bib, link));
    if (link) body.append(notice);
    return body;
  }

  window.KagentAnswerView = {render};
})();
