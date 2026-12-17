module.exports = async function checkSourceLinks() {
  const check = (value, message) => { if (!value) throw Error(message); };
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const opened = [], copies = [];
  const invoke = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = async (name, args) => {
    if (["open_literature_doi","open_pubmed_record","open_research_source","open_preferred_research_source"].includes(name)) {
      opened.push([name,args]);
      return;
    }
    return invoke(name,args);
  };
  Object.defineProperty(navigator, "clipboard", {configurable:true, value:{
    async writeText(value) { copies.push(value); },
  }});
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace();
    await tick();
    const urls = ["https://doi.org/10.1234/data%2F1","https://zenodo.org/records/42",
      "https://pubmed.ncbi.nlm.nih.gov/123/","https://doi.org/10.1234/" + "omics".repeat(25)];
    const input = document.getElementById("chat-question");
    input.value = "上面你给我的数据集的链接地址";
    input.dispatchEvent(new Event("input"));
    document.getElementById("chat-form").requestSubmit();
    await tick();
    const request = window.chatRequests.at(-1);
    request.complete({request_id:request.requestId, user:request.question, mode:"replay", action:"research",
      source_urls:[...urls, "https://doi.org/10.1234/omitted"], answer:[
        "上次检索的链接", "[1] 单细胞\nDOI：" + urls[0], "[2] 空间蛋白组\n来源链接：" + urls[1],
        "[3] 论文\nPMID 123 · " + urls[2], "[4] GWAS\nDOI：" + urls[3],
        "DOI：https://doi.org/10.1234/unverified"
      ].join("\n\n")});
    await tick();
    const row = document.getElementById("chat-log").lastElementChild;
    const links = [...row.querySelectorAll(".doi-source")];
    check(!opened.length && !copies.length && !row.querySelector(".preferred-source"),
      "replaying sources never opens a browser or copies links automatically");
    check(links.length === urls.length && links.every((a,i) => a.textContent === urls[i] && a.offsetWidth && !a.closest("[hidden]")),
      "all verified links display their full original URLs, including the fourth one");
    check(row.scrollWidth <= row.clientWidth + 1, "long links fit a narrow chat");
    row.querySelector(".copy-source-links").click();
    await tick();
    check(copies.length === 1 && copies[0] === urls.join("\n"), "copy uses only displayed, verified addresses");
    navigator.clipboard.writeText = async () => { throw Error("Denied"); };
    row.querySelector(".copy-source-links").click();
    await tick();
    check(!row.querySelector(".copy-source-links").disabled && row.querySelector(".copy-source-status").textContent.includes("复制失败"),
      "clipboard failure leaves the links available for retry");
    for (const link of links.slice(0,3)) link.click();
    await tick();
    check(opened.length === 3 && opened[0][1].doi === "10.1234/data/1" &&
      opened[1][1].url === urls[1] && opened[2][1].pmid === "123", "each link retains its native open action");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch (error) { await fetch("/report",{method:"POST",body:String(error.stack || error)}); }
};
