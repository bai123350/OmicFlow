module.exports = async function modelApiRouteSettings() {
  const original = window.__TAURI__.core.invoke;
  const primary = "https://primary.invalid/v1/";
  const secondary = "https://secondary.invalid/v1/";
  const direct = {mode:"direct"};
  const stored = new Map([[primary, null], [secondary, direct]]);
  const view = (baseUrl, route) => ({base_url:baseUrl, route, loopback:false});
  let delayedRead;
  window.__TAURI__.core.invoke = async (name, args) => {
    if (name === "get_model_api_route") {
      if (args.baseUrl === primary && stored.get(primary) === undefined) {
        return new Promise(resolve => { delayedRead = resolve; });
      }
      return view(args.baseUrl, stored.get(args.baseUrl));
    }
    if (name === "save_model_api_route") {
      if (JSON.stringify(args.previous) !== JSON.stringify(stored.get(args.baseUrl))) {
        throw Error("此 API 地址的路由已更新，请重新读取。");
      }
      stored.set(args.baseUrl, args.route);
      return view(args.baseUrl, args.route);
    }
    return original(name, args);
  };
  const get = id => document.getElementById("model-api-route-" + id);
  const routeFor = baseUrl => document.dispatchEvent(new CustomEvent("kagent:model-api-address", {
    detail:{provider:"custom", baseUrl},
  }));
  const waitFor = async (check, description) => {
    for (let attempt = 0; attempt < 80; attempt++) {
      if (check()) return;
      await new Promise(resolve => setTimeout(resolve, 25));
    }
    throw Error(description);
  };
  const details = document.getElementById("model-api-routing");
  try {
    routeFor(primary);
    details.open = true;
    await waitFor(() => get("base").textContent === primary, "read primary route");
    stored.set(primary, direct);
    get("form").requestSubmit();
    await waitFor(() => !get("reload").hidden, "offer reload after a version conflict");
    get("reload").click();
    await waitFor(() => get("mode").value === "direct", "reload the server's saved route");
    get("mode").value = "inherit";
    get("form").requestSubmit();
    await waitFor(() => stored.get(primary) === null && get("status").textContent.includes("已保存"),
      "save with the new revision");

    stored.delete(primary);
    details.open = false;
    await new Promise(resolve => setTimeout(resolve, 50));
    details.open = true;
    await waitFor(() => delayedRead, "reopening reloads the current route");
    routeFor(secondary);
    await waitFor(() => get("base").textContent === secondary, "read the newly selected API base");
    delayedRead(view(primary, null));
    await new Promise(resolve => setTimeout(resolve, 50));
    if (get("base").textContent !== secondary || get("mode").value !== "direct") {
      throw Error("a late read must not replace the current API base's route");
    }
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
};
