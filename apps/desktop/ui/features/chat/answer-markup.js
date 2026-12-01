"use strict";

(() => {
  // The answer view supports prose formatting only. Text from a model or paper
  // never supplies HTML, attributes, image sources, or navigation targets.
  const heading = /^ {0,3}(#{1,6})[ \t]+(.+)$/u;
  const fence = /^ {0,3}(\x60{3,}|~{3,})(.*)$/u;
  const rule = /^ {0,3}(?:([-*_])(?:[ \t]*\1){2,})[ \t]*$/u;
  const bullet = /^( *)([-+*]|\d{1,9}[.)])[ \t]+(.+)$/u;
  const quote = /^ {0,3}>[ \t]?/u;

  function inline(node, text, citation) {
    // Index equal-length backtick runs so unmatched or very long input doesn't
    // repeatedly scan the rest of the paragraph looking for a closing fence.
    const ticks = new Map(), closing = new Map();
    for (const match of text.matchAll(/\x60+/gu)) {
      const previous = ticks.get(match[0].length);
      if (previous !== undefined) closing.set(previous, match.index);
      ticks.set(match[0].length, match.index);
    }
    const tokens = /\\([\\\x60*_[\]()#!|>~.-])|\x60+|\*+|_+|\[([1-9]\d*)\](?!\()/gu;
    const stack = [];
    let target = node, offset = 0, match;
    while ((match = tokens.exec(text))) {
      const marker = match[0];
      if (offset < match.index) target.append(text.slice(offset, match.index));
      offset = tokens.lastIndex;
      if (match[1]) {
        target.append(match[1]);
      } else if (match[2]) {
        target.append(citation?.(Number(match[2])) || marker);
      } else if (marker[0] === "\x60" && closing.has(match.index)) {
        const end = closing.get(match.index);
        const code = document.createElement("code");
        const raw = text.slice(offset, end).replace(/\n/gu, " ");
        code.textContent = /^ .+ $/u.test(raw) && raw.trim() ? raw.slice(1, -1) : raw;
        target.append(code);
        offset = tokens.lastIndex = end + marker.length;
      } else if (marker[0] === "\x60" || marker.length > 3 ||
                 (marker[0] === "_" && /[A-Za-z0-9]/u.test(text.charAt(match.index - 1)) &&
                                        /[A-Za-z0-9]/u.test(text.charAt(offset)))) {
        target.append(marker);
      } else if (stack.at(-1)?.marker === marker) {
        const frame = stack.pop();
        const styled = document.createElement(marker.length === 1 ? "em" : "strong");
        if (marker.length === 3) {
          const italic = document.createElement("em");
          italic.append(target);
          styled.append(italic);
        } else styled.append(target);
        target = frame.parent;
        target.append(styled);
      } else if (offset < text.length && !/\s/u.test(text[offset]) && !stack.some(frame => frame.marker === marker)) {
        stack.push({marker, parent:target});
        target = document.createDocumentFragment();
      } else target.append(marker);
    }
    if (offset < text.length) target.append(text.slice(offset));
    while (stack.length) {
      const frame = stack.pop();
      frame.parent.append(frame.marker, target);
      target = frame.parent;
    }
  }

  function prose(tag, text, citation) {
    const node = document.createElement(tag);
    inline(node, text, citation);
    return node;
  }

  function cells(line) {
    return line.trim().replace(/^\||(?<!\\)\|$/gu, "").split(/(?<!\\)\|/u).map(cell => cell.trim());
  }

  function tableAt(lines, index, citation) {
    const separator = lines[index + 1];
    if (!separator || !lines[index].includes("|") || !/^[ :|\t-]+$/u.test(separator) || !separator.includes("|")) return null;
    const columns = cells(separator);
    const titles = cells(lines[index]);
    if (titles.length !== columns.length || !columns.every(col => /^:?-{3,}:?$/u.test(col))) return null;
    const wrap = document.createElement("div");
    wrap.className = "answer-table-wrap";
    const table = document.createElement("table");
    const header = table.createTHead().insertRow();
    for (const title of titles) {
      const cell = prose("th", title, citation);
      cell.scope = "col";
      header.append(cell);
    }
    const body = table.createTBody();
    index += 2;
    while (index < lines.length && lines[index].includes("|")) {
      const values = cells(lines[index]);
      // Keep an unrelated pipe-containing paragraph outside the table.
      if (values.length !== columns.length) break;
      const row = body.insertRow();
      values.forEach(value => inline(row.insertCell(), value, citation));
      index++;
    }
    wrap.append(table);
    return {node:wrap, end:index};
  }

  function listBlock(parent, lines, index, citation) {
    const levels = [];
    while (index < lines.length) {
      const line = lines[index];
      const item = bullet.exec(line);
      if (!item) {
        if (!line.trim() && bullet.test(lines[index + 1] || "")) { index++; continue; }
        if (line.trim() && /^ +\S/u.test(line)) {
          levels.at(-1).item.append("\n");
          inline(levels.at(-1).item, line.trimStart(), citation);
          index++;
          continue;
        }
        break;
      }
      const depth = item[1].length;
      const tag = /^\d/u.test(item[2]) ? "ol" : "ul";
      while (levels.length && levels.at(-1).depth > depth) levels.pop();
      if (levels.at(-1)?.depth === depth && levels.at(-1).tag !== tag) levels.pop();
      if (levels.at(-1)?.depth !== depth) {
        const list = document.createElement(tag);
        if (tag === "ol") list.start = parseInt(item[2], 10);
        (levels.at(-1)?.item || parent).append(list);
        levels.push({depth, tag, list, item:null});
      }
      const level = levels.at(-1);
      level.item = prose("li", item[3], citation);
      level.list.append(level.item);
      index++;
    }
    return index;
  }

  function render(text, standaloneLine, citation) {
    const root = document.createDocumentFragment();
    const lines = text.replace(/\r\n?/gu, "\n").split("\n");
    let paragraph = [];
    function flush() {
      if (paragraph.length) root.append(prose("p", paragraph.join("\n"), citation));
      paragraph = [];
    }
    let i = 0;
    while (i < lines.length) {
      const line = lines[i++];
      if (!line.trim()) { flush(); continue; }
      const start = fence.exec(line);
      if (start || /^(?: {4}|\t)/u.test(line)) {
        flush();
        const raw = [];
        if (start) {
          while (i < lines.length) {
            const next = lines[i++];
            const end = fence.exec(next);
            if (end && end[1][0] === start[1][0] && end[1].length >= start[1].length && !end[2].trim()) break;
            raw.push(next);
          }
        } else {
          raw.push(line.replace(/^(?: {4}|\t)/u, ""));
          while (i < lines.length && /^(?: {4}|\t)/u.test(lines[i])) raw.push(lines[i++].replace(/^(?: {4}|\t)/u, ""));
        }
        const pre = document.createElement("pre"), code = document.createElement("code");
        code.textContent = raw.join("\n");
        pre.append(code);
        root.append(pre);
        continue;
      }
      if (standaloneLine && /^(?:DOI：|PMID |来源链接：)/u.test(line)) {
        const source = standaloneLine(line);
        if (source) { flush(); root.append(source); continue; }
      }
      const title = heading.exec(line);
      if (title) {
        flush();
        root.append(prose("h" + Math.min(6, title[1].length + 1), title[2].replace(/[ \t]+#+[ \t]*$/u, ""), citation));
        continue;
      }
      if (rule.test(line)) { flush(); root.append(document.createElement("hr")); continue; }
      if (bullet.test(line)) { flush(); i = listBlock(root, lines, i - 1, citation); continue; }
      if (quote.test(line)) {
        flush();
        const content = [line.replace(quote, "")];
        while (i < lines.length && quote.test(lines[i])) content.push(lines[i++].replace(quote, ""));
        const block = document.createElement("blockquote");
        for (const part of content.join("\n").split(/\n\s*\n/u)) block.append(prose("p", part, citation));
        root.append(block);
        continue;
      }
      const table = tableAt(lines, i - 1, citation);
      if (table) { flush(); root.append(table.node); i = table.end; continue; }
      // Models often put a numbered subsection and the first sentence on one
      // line, e.g. "**1. 疾病全貌。**《Liver cancer》…".
      const lead = /^\s*(\*\*|__)(.{1,180}?)\1[ \t]*(.*)$/u.exec(line);
      const label = lead?.[2].trim();
      if (label && (/^\d{1,3}[.、．)]\s*\S/u.test(label) || /[：:]$/u.test(label))) {
        flush();
        root.append(prose("h3", label, citation));
        if (lead[3]) paragraph.push(lead[3]);
      } else paragraph.push(line);
    }
    flush();
    return root;
  }

  window.KagentAnswerMarkup = {render};
})();
