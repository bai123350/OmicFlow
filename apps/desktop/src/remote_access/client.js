"use strict";
(() => {
  const get = id => document.getElementById(id);
  let token = location.hash.slice(1);
  history.replaceState(null, "", location.pathname);
  const messages = {
    400:"问题需要在 4096 个 UTF-8 字节以内，请检查内容。",
    401:"配对码已失效，请从桌面获取当前配对链接。",
    403:"此共享会话没有开放远程问答，或请求来源未获允许。",
    409:"桌面模型已更换，请在桌面重新启动接入。",
    429:"已有问答在运行，或本次配对已用完 24 次问答额度。",
    502:"模型未能完成本次问答，请在桌面检查模型配置。",
  };
  async function api(path, data) {
    const headers = {Authorization:"Bearer " + token};
    if (data) headers["Content-Type"] = "application/json";
    const response = await fetch(path, {method:data ? "POST" : "GET",headers,
      credentials:"omit",cache:"no-store",redirect:"error",referrerPolicy:"no-referrer",
      body:data ? JSON.stringify(data) : undefined});
    if (!response.ok) throw Error(messages[response.status] || "请求失败，请确认桌面接入仍在运行。");
    return response.json();
  }
  function turn(row) {
    const item=document.createElement("article"), question=document.createElement("strong"), answer=document.createElement("p");
    question.textContent=row.user; answer.textContent=row.answer;
    item.append(question,answer); return item;
  }
  async function refresh() {
    try {
      const state=await api("/api/history");
      get("scope").textContent=state.project + " · 会话 " + state.session_id;
      get("history").replaceChildren(...state.history.map(turn));
      get("remote").replaceChildren(...state.remote.map(turn));
      get("status").textContent=state.history.length ? "" : "桌面会话尚无已保存的问答。";
      get("session").hidden=false; get("pair").hidden=true; get("discussion").hidden=!state.allow_questions;
    } catch(e) {
      get("session").hidden=true; get("discussion").hidden=true; get("scope").textContent="";
      get("history").replaceChildren(); get("remote").replaceChildren(); get("pair").hidden=false;
      get("status").textContent=e.message;
    }
  }
  get("pair").addEventListener("submit",e=>{
    e.preventDefault(); token=get("token").value.trim(); get("token").value=""; refresh();
  });
  get("refresh").addEventListener("click",refresh);
  get("ask").addEventListener("submit",async e=>{
    e.preventDefault(); const field=get("question"),question=field.value.trim(); if(!question || field.disabled)return;
    field.disabled=true; get("send").disabled=true; get("status").textContent="正在等待模型…";
    try {const result=await api("/api/ask",{question}); get("remote").append(turn(result.turn)); field.value=""; get("status").textContent="";}
    catch(error){get("status").textContent=error.message;}
    finally {field.disabled=false; get("send").disabled=false;}
  });
  if (token) refresh();
})();
