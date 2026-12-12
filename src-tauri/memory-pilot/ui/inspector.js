import {bindLibrary} from "./library.js";
import {bindDreaming} from "./dreaming.js";
import {bindLearning} from "./learning.js";
export function bindInspector(doc, invoke) {
  const el = id => doc.getElementById(id);
  const records = el("records");
  const notice = el("notice");
  let generation = 0;
  let lease;
  let timer;
  const learning=bindLearning(doc,request,records,notice);
  const library=bindLibrary(doc,invoke);
  const dreams=bindDreaming(doc,invoke,library);
  function clear() {
    records.replaceChildren();
    notice.textContent = "";
  }
  function invalidate() {
    generation++;
    clearTimeout(timer);
    lease = undefined;
    clear();
    el("controls").disabled = true;
    learning.reset(); dreams.reset(); library.reset();
  }
  function lock() {
    invalidate();
    el("query").value = "";
    return invoke("memory_lock", {}).catch(() => {});
  }
  async function request(action, data, render) {
    const current = ++generation;
    clear();
    try {
      const result = await invoke(action, { ...data, lease });
      if (current === generation) render(result);
    } catch (error) {
      if (current === generation) notice.textContent = String(error);
    }
  }
  function button(parent, name, handler) {
    const b = doc.createElement("button");
    b.textContent = name;
    b.onclick = handler;
    parent.append(b);
  }
  function card(item) {
    const section = doc.createElement("section");
    const title = doc.createElement("h2");
    title.textContent = item.topic || item.class;
    const body = doc.createElement("p");
    body.textContent = item.content;
    const details = doc.createElement("p");
    details.textContent = [item.status, item.class, JSON.stringify(item.scope),
      item.source || item.sources?.join(", "), ...item.reasons || [],
      item.score === undefined ? "" : "Score " + item.score].filter(Boolean).join(" · ");
    section.append(title, body, details);
    const ref = { id: item.id, revision: item.revision };
    if (item.status === "verified") {
      button(section, item.pinned ? "Unpin" : "Pin", () => request("chat_pin", { ...ref, pinned: !item.pinned }, search));
      if (el("index").checked) {
        const correction = doc.createElement("textarea");
        correction.setAttribute("aria-label", "Corrected statement");
        section.append(correction);
        button(section, "Submit correction", () => request("chat_correct", { ...ref, content: correction.value }, card));
      }
    } else {
      button(section, "Confirm", () => request("chat_confirm", ref, card));
    }
    button(section, "Delete memory", () => request("chat_forget", ref, () => {notice.textContent = "Memory deleted.";}));
    records.append(section);
  }
  function search() {
    return request("chat_search", { query: el("query").value, budget: Number(el("budget").value) }, result => {
      notice.textContent = [result.used + " / " + result.budget + " estimated tokens", result.exclusion].filter(Boolean).join(" · ");
      result.evidence.forEach(card);
    });
  }
  function turn(remember) {
    return request("chat_turn", {message: el("query").value, model: el("model").value, remember, budget: Number(el("budget").value)}, result => {
      notice.textContent = result.reply.assistant.text;
      result.reply.untrusted_evidence.forEach(card);
      if (result.candidate) card(result.candidate);
    });
  }
  el("approve").onclick = () => {
    invalidate();
    return request("chat_open", {room: el("room").value, index: el("index").checked,learning:el("learnOpt").checked,...(el("libOpt").checked?{library:true}:{}),...(el("dreamOpt").checked?{dream:true}:{})}, result => {
      lease = result;
      if(el("libOpt").checked) void library.open(lease);
      if(el("dreamOpt").checked) void dreams.open(lease);
      el("controls").disabled = false;
      el("remember").disabled = !el("index").checked || el("model").value === "remote-mock";
      if(el("learnOpt").checked){el("remember").disabled=true;void learning.open();}
      else notice.textContent = "Native approval granted.";
      timer = setTimeout(lock, 15 * 60 * 1000);
    });
  };
  el("room").onchange = lock;
  el("index").onchange = lock;
  el("learnOpt").onchange=lock;
  el("dreamOpt").onchange=lock; el("libOpt").onchange=lock;
  el("model").onchange = lock;
  el("lock").onclick = lock;
  el("search").onclick = search;
  el("send").onclick = () => turn(false);
  el("remember").onclick = () => turn(true);
  el("review").onclick = () => request("chat_queue", {}, rows => {notice.textContent = rows.length + " pending"; rows.forEach(card);});
  for (const enabled of [false,true]) {
    el(enabled ? "enable" : "disable").onclick = () => {
      if (!enabled) {dreams.reset(); library.reset();}
      return request("chat_enable", {enabled}, () => {notice.textContent = enabled ? "Memory enabled." : "Memory disabled for this conversation.";});
    };
  }
  return lock;
}
