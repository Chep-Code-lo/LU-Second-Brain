import { createClient } from "./dashboard-client.js";
import { renderData } from "./dashboard-data.js";
import { renderKnowledge } from "./dashboard-knowledge.js";
const routes = [["overview", "Overview", "Tổng quan", "layout-dashboard", 0], ["memory", "Memory", "Bộ nhớ", "brain", 0], ["learning", "Learning", "Học tập", "layers", 0], ["experiences", "Experiences", "Kinh nghiệm", "book-open", 0], ["dreaming", "Dreaming", "Dreaming", "moon", 1], ["graph", "Knowledge Graph", "Đồ thị tri thức", "network", 1], ["documents", "Documents", "Tài liệu", "files", 1], ["review", "Review Center", "Hàng chờ duyệt", "inbox", 1], ["activity", "Activity", "Hoạt động", "history", 2], ["performance", "Performance", "Hiệu năng", "gauge", 2], ["privacy", "Privacy & Security", "Quyền riêng tư", "shield-check", 2], ["backup", "Backup & Recovery", "Sao lưu & phục hồi", "archive", 2], ["settings", "Settings", "Cài đặt", "settings", 2], ["health", "System Health", "Tình trạng hệ thống", "heart-pulse", 2]];
const groups = [["Workspace", "Không gian làm việc"], ["Knowledge", "Tri thức"], ["System", "Hệ thống"]];
const requirements = {
  memory: "memory",
  learning: "learn",
  experiences: "learn",
  dreaming: "dream",
  graph: "library",
  documents: "library",
  review: "memory",
  activity: "memory",
  performance: "memory"
};
const ns = "http://www.w3.org/2000/svg";
export function bindDashboard(doc, invoke) {
  const el = id => doc.getElementById(id),
    win = doc.defaultView;
  let lang = "en",
    route = "overview",
    view = 0,
    stack = [],
    delay,
    closed = false,
    approvalTicket,
    disposeView = () => {},
    params = {};
  const t = (en, vi) => lang === "vi" ? vi : en;
  const client = createClient(invoke, () => {
    stack = [];
    params = {};
    render();
  });
  function make(parent, tag, value = "", className = "") {
    const n = doc.createElement(tag);
    n.textContent = String(value ?? "");
    if (className) n.className = className;
    parent.append(n);
    return n;
  }
  function icon(parent, name) {
    const svg = doc.createElementNS(ns, "svg");
    svg.setAttribute("class", "icon");
    svg.setAttribute("aria-hidden", "true");
    const use = doc.createElementNS(ns, "use");
    use.setAttribute("href", "dashboard-icons.svg#" + name);
    svg.append(use);
    parent.append(svg);
  }
  function iconButton(id, symbol, title) {
    const b = el(id);
    b.replaceChildren();
    icon(b, symbol);
    b.title = title;
    b.setAttribute("aria-label", title);
  }
  function nav() {
    const list = el("nav");
    list.replaceChildren();
    groups.forEach((g, i) => {
      make(list, "h2", t(...g));
      for (const [key, en, vi, symbol, group] of routes.filter(r => r[4] === i)) {
        const b = make(list, "button");
        icon(b, symbol);
        make(b, "span", t(en, vi));
        b.dataset.route = key;
        if (key === route) b.setAttribute("aria-current", "page");
        b.onclick = () => go(key);
      }
    });
    iconButton("back", "chevron-left", t("Back", "Quay lại"));
    iconButton("reload", "refresh-cw", t("Refresh view", "Làm mới"));
    iconButton("menu", "menu", t("Navigation", "Điều hướng"));
    iconButton("theme", doc.documentElement.dataset.theme === "dark" ? "sun" : "moon", t("Switch theme", "Đổi giao diện"));
    doc.documentElement.lang = lang;
    el("nav").setAttribute("aria-label", t("Workspace navigation", "Điều hướng không gian làm việc"));
    el("lang").textContent = lang === "en" ? "Tiếng Việt" : "English";
    el("skip").textContent = t("Skip to workspace", "Đến nội dung");
    el("environment").textContent = t("Local synthetic pilot", "Pilot cục bộ · dữ liệu tổng hợp");
    el("access").textContent = client.session ? t("Lock session", "Khóa phiên") : t("Session access", "Quyền truy cập");
    el("back").disabled = !stack.length;
  }
  function go(key, data = {}, record = true) {
    if (!routes.some(r => r[0] === key)) return;
    if (approvalTicket && route !== key) {
      approvalTicket = undefined;
      void client.lock();
    }
    if (record && (route !== key || Object.keys(data).length)) stack = [...stack.slice(-15), {
      route,
      params
    }];
    route = key;
    params = data;
    doc.querySelector(".shell").classList.remove("menu-open");
    el("menu").setAttribute("aria-expanded", "false");
    render();
    el("workspace").focus();
  }
  function render() {
    disposeView();
    disposeView = () => {};
    clearTimeout(delay);
    const ticket = ++view;
    if (closed) return;
    nav();
    doc.documentElement.lang = lang;
    const item = routes.find(x => x[0] === route);
    el("sectionLabel").textContent = t(...groups[item[4]]);
    el("title").textContent = el("crumb").textContent = t(item[1], item[2]);
    const body = el("content"),
      notice = el("state");
    body.replaceChildren();
    notice.textContent = "";
    const valid = () => ticket === view && !closed;
    const setState = message => {
      if (valid()) notice.textContent = message;
    };
    function btn(parent, name, fn, css = "") {
      const b = make(parent, "button", name, css);
      b.type = "button";
      b.onclick = async () => {
        if (!valid() || b.disabled) return;
        b.disabled = true;
        try {
          await fn();
        } catch (error) {
          failure(error);
        } finally {
          if (valid()) b.disabled = false;
        }
      };
      return b;
    }
    function card(title, parent = body) {
      const n = make(parent, "section", "", "card");
      if (title) make(n, "h2", title);
      return n;
    }
    function row(parent, label, value) {
      const r = make(parent, "div", "", "row");
      make(r, "span", label);
      make(r, "strong", value);
      return r;
    }
    function field(parent, label, type = "text", value = "", options) {
      const lab = make(parent, "label", label);
      const n = make(lab, options ? "select" : type === "textarea" ? "textarea" : "input");
      if (options) {
        for (const item of options) {
          const [id, caption] = Array.isArray(item) ? item : [item, item];
          make(n, "option", caption).value = id;
        }
      } else if (type !== "textarea") n.type = type;
      if (type === "checkbox") {
        lab.className = "check";
        n.checked = Boolean(value);
      } else n.value = value;
      return n;
    }
    function failure(error) {
      if (!valid() || String(error) === "Error: stale") return;
      const changed = String(error).includes("changed");
      body.replaceChildren();
      const box = card(changed ? t("Record changed", "Bản ghi đã thay đổi") : t("View unavailable", "Mục này chưa khả dụng"));
      make(box, "p", changed ? t("Refresh and review the current revision.", "Làm mới rồi duyệt lại revision hiện tại.") : t("Check the current session and permissions.", "Kiểm tra phiên và các quyền đã cấp."));
      btn(box, t("Refresh", "Làm mới"), render);
      setState("");
    }
    async function read(cmd, args = {}) {
      if (!valid()) throw Error("stale");
      const result = await client.call(cmd, args);
      if (!valid()) throw Error("stale");
      return result;
    }
    async function mutate(cmd, args, next) {
      if (!valid()) return;
      await read(cmd, args);
      if (valid()) {
        if (next) go(next);else render();
      }
    }
    const empty = (parent, message = t("No matching records.", "Chưa có bản ghi phù hợp.")) => make(parent, "p", message, "muted");
    function pages(p, answer) {
      const bar = make(body, "div", "", "actions");
      const offset = p.offset || 0;
      const back = btn(bar, t("Previous page", "Trang trước"), () => go(route, {
        ...params,
        page: {
          ...p,
          offset: Math.max(0, offset - 20),
          head: answer.head
        }
      }, false));
      back.disabled = !offset;
      make(bar, "span", t("Page ", "Trang ") + (Math.floor(offset / 20) + 1), "meta");
      const next = btn(bar, t("Next page", "Trang sau"), () => go(route, {
        ...params,
        page: {
          ...p,
          offset: answer.next,
          head: answer.head
        }
      }, false));
      next.disabled = answer.next == null;
    }
    function search(input, update) {
      input.oninput = () => {
        clearTimeout(delay);
        delay = setTimeout(() => {
          if (valid()) update(input.value);
        }, 320);
      };
    }
    const ctx = {
      doc,
      body,
      route,
      params,
      t,
      make,
      btn,
      card,
      row,
      field,
      read,
      mutate,
      pages,
      empty,
      go,
      search,
      setState,
      render,
      valid,
      session: client.session,
      metrics: client.measurements,
      onDispose: fn => {
        if (valid()) disposeView = fn;
      }
    };
    function approval() {
      if (approvalTicket) {
        const pending = card(t("Waiting for native approval", "Đang chờ phê duyệt native"));
        btn(pending, t("Cancel request", "Hủy yêu cầu"), () => {
          approvalTicket = undefined;
          return client.lock();
        });
        return;
      }
      const box = card(t("Authorize a workspace", "Cấp quyền cho không gian làm việc"));
      make(box, "p", t("Select a synthetic room and the data this session may use.", "Chọn phòng tổng hợp và dữ liệu phiên này được dùng."), "muted");
      const form = make(box, "div", "", "form");
      const room = field(form, t("Room and scope", "Phòng và phạm vi"), "text", "alpha-a", ["alpha-a", "alpha-b", "beta", "global-a", "global-b", "writer-a", "writer-b", "editor", "personal-a", "personal-b", "other-owner", "private"]);
      const index = field(form, t("Index sources in this room", "Lập chỉ mục nguồn của phòng"), "checkbox");
      const learn = field(form, t("Learning and review", "Học tập và duyệt"), "checkbox");
      const dream = field(form, t("Dreaming jobs", "Công việc Dreaming"), "checkbox");
      const library = field(form, t("Documents and graph", "Tài liệu và đồ thị"), "checkbox");
      const approve = btn(form, t("Request native approval", "Yêu cầu phê duyệt native"), async () => {
        const choice = {
          room: room.value,
          index: index.checked,
          learn: learn.checked,
          dream: dream.checked,
          library: library.checked
        };
        const ticket = Symbol();
        approvalTicket = ticket;
        try {
          await client.open(choice);
        } catch (error) {
          if (approvalTicket === ticket && !closed) {
            approvalTicket = undefined;
            render();
            el("state").textContent = t("Approval unavailable or declined.", "Phiên chưa được cấp quyền hoặc đã bị từ chối.");
          }
        } finally {
          if (approvalTicket === ticket) approvalTicket = undefined;
        }
      }, "primary");
      const sync = () => {
        approve.disabled = room.value === "private" || !index.checked && (learn.checked || dream.checked || library.checked);
      };
      for (const input of [room, index, learn, dream, library]) input.onchange = sync;
      make(form, "small", t("Private rooms exclude persistent Second Brain data. Additional purposes require source indexing.", "Phòng riêng tư loại trừ dữ liệu bền vững. Quyền bổ sung yêu cầu lập chỉ mục nguồn."), "muted");
    }
    async function show() {
      if (route === "privacy") {
        if (!client.session) {
          approval();
          return;
        }
        const s = await read("dashboard_session");
        const box = card(t("Native session", "Phiên native"));
        row(box, t("Owner", "Chủ sở hữu"), s.owner);
        row(box, t("Scope", "Phạm vi"), Object.values(s.scope).filter(Boolean).join(" · "));
        row(box, t("Room", "Phòng"), s.room);
        row(box, t("Expires", "Hết hạn"), new Date(client.session.expiresAt).toLocaleTimeString(lang));
        for (const [key, value] of Object.entries(s.purposes)) row(box, key, value ? t("Granted", "Đã cấp") : t("Not granted", "Chưa cấp"));
        make(box, "p", t("Private rooms exclude persistent learning. Protected evidence stays local. Cloud sync and remote enrichment are disabled.", "Phòng riêng tư không lưu học tập dài hạn. Chứng cứ được bảo vệ ở cục bộ. Đồng bộ cloud và bổ sung dữ liệu qua mạng đang tắt."));
        btn(box, t("Lock or switch room", "Khóa hoặc đổi phòng"), () => client.lock());
        btn(box, t("Disable memory in this room", "Tắt bộ nhớ trong phòng"), async () => {
          await read("chat_enable", {
            enabled: false
          });
          await client.lock();
        }, "danger");
        return;
      }
      if (requirements[route] && !client.session?.purposes[requirements[route]] || route === "overview" && !client.session) {
        const box = card(t("Authorization required", "Cần cấp quyền"));
        make(box, "p", t("Choose the room and permissions to display its data.", "Chọn phòng và cấp quyền để xem dữ liệu."));
        btn(box, t("Manage session access", "Quản lý quyền phiên"), () => go("privacy"), "primary");
        return;
      }
      if (["dreaming", "graph", "documents"].includes(route)) await renderKnowledge(ctx);else await renderData(ctx);
    }
    setState(t("Loading…", "Đang tải…"));
    show().then(() => setState(""), failure);
  }
  el("back").onclick = () => {
    const prior = stack.pop();
    if (prior) go(prior.route, prior.params, false);
  };
  el("reload").onclick = render;
  el("lang").onclick = () => {
    lang = lang === "en" ? "vi" : "en";
    render();
  };
  el("theme").onclick = () => {
    const root = doc.documentElement;
    root.dataset.theme = root.dataset.theme === "dark" ? "light" : "dark";
    nav();
  };
  el("access").onclick = () => client.session ? client.lock() : go("privacy");
  el("menu").onclick = () => {
    const open = doc.querySelector(".shell").classList.toggle("menu-open");
    el("menu").setAttribute("aria-expanded", String(open));
  };
  const focus = () => {
    if (client.session) void client.call("dashboard_session").catch(() => {});
  };
  win?.addEventListener("focus", focus);
  render();
  return {
    go,
    lock: () => client.lock(),
    dispose() {
      closed = true;
      disposeView();
      clearTimeout(delay);
      win?.removeEventListener("focus", focus);
      return client.lock();
    }
  };
}
