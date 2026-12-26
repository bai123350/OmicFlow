"use strict";

// Keep the original row objects and their human decisions untouched. Vocabulary
// indices only identify terms. They carry no document frequencies or labels.
globalThis.OmicFlowScreeningPriority = function screeningPriority(rows) {
  const labeled=[], pending=[];
  let included=0;
  for(const paper of rows) {
    if(paper.blocked) continue;
    if(paper.decision==="pending") pending.push(paper);
    if(paper.decision==="include"||paper.decision==="exclude") {
      labeled.push(paper);
      if(paper.decision==="include") included++;
    }
  }
  const vocabulary=new Map();
  function vector(paper) {
    const source=paper.sources.find(s=>!s.blocked&&s.text);
    const text=(paper.title.slice(0,512)+" "+(source?.text||"").slice(0,2048)).normalize("NFKC").toLowerCase();
    const ids=new Set();
    // Han bigrams work without a word segmenter. Keep repeated words binary.
    for(const match of text.matchAll(/(?=(\p{Script=Han}{2}))\p{Script=Han}|\p{Script=Han}|(?:(?!\p{Script=Han})[\p{L}\p{N}])+/gu)) {
      const term=match[1]||match[0];
      if(term.length<2) continue;
      if(!vocabulary.has(term)) vocabulary.set(term,vocabulary.size);
      ids.add(vocabulary.get(term));
      if(ids.size>=192) break;
    }
    return {paper,terms:[...ids],norm:Math.sqrt(ids.size||1)};
  }
  // Difference of mean cosine similarities to each revealed class (Rocchio).
  // Build a separate model for every replay. Only reveal the chosen row.
  function model() {
    const yes=new Float64Array(vocabulary.size),no=new Float64Array(vocabulary.size);
    let positive=0,negative=0;
    function reveal(doc) {
      const include=doc.paper.decision==="include";
      if(include) positive++; else negative++;
      const weights=include?yes:no;
      for(const id of doc.terms) weights[id]+=1/doc.norm;
      return positive;
    }
    function score(doc) {
      let sum=0;
      for(const id of doc.terms) sum+=yes[id]/(positive||1)-no[id]/(negative||1);
      return sum/doc.norm;
    }
    return {reveal,score};
  }
  let examples;
  function rank() {
    if(!labeled.length||pending.length<2) return rows;
    examples??=labeled.map(vector);
    const candidates=pending.map(vector);
    const live=model();
    examples.forEach(live.reveal);
    const ordered=candidates.map(doc=>({paper:doc.paper,score:live.score(doc)}))
      .sort((a,b)=>b.score-a.score);
    let i=0;
    return rows.map(p=>p.decision==="pending"&&!p.blocked?ordered[i++].paper:p);
  }
  function replay() {
    examples??=labeled.map(vector);
    const trial=model(), remaining=examples.slice(), points=[];
    const limit=Math.min(50,remaining.length);
    let baseline=0;
    for(let read=1; read<=limit; read++) {
      let best=0, top=-Infinity;
      for(let i=0;i<remaining.length;i++) {
        const score=trial.score(remaining[i]);
        if(score>top) {top=score;best=i;}
      }
      const found=trial.reveal(remaining.splice(best,1)[0]);
      if(labeled[read-1].decision==="include") baseline++;
      points.push({read,baseline,found});
    }
    return points;
  }
  return {rank,replay,included,excluded:labeled.length-included};
};
