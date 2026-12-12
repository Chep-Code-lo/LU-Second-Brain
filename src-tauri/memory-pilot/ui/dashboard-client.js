// Native session state exists only in this closure. Domain selection never issues grants.
const domains = {
  dashboard_session: "memory",
  dashboard_overview: "memory",
  dashboard_memories: "memory",
  dashboard_memory: "memory",
  dashboard_feed: "memory",
  chat_correct: "index",
  chat_pin: "memory",
  chat_forget: "memory",
  chat_confirm: "memory",
  chat_enable: "memory",
  chat_search: "memory",
  dashboard_learning: "learn",
  learning_panel: "learn",
  learning_review: "learn",
  learning_amend: "learn",
  learning_submit: "learn",
  learning_settings: "learn",
  dream_panel: "dream",
  dream_inspect: "dream",
  dream_enqueue: "dream",
  dream_pulse: "dream",
  dream_settings: "dream",
  dream_control: "dream",
  dream_review: "dream",
  dashboard_library_evidence: "library",
  graph_node: "library",
  graph_walk: "library",
  graph_search: "library",
  graph_change: "library",
  library_list: "library",
  library_import: "library",
  library_files: "library",
  library_change: "library",
  library_search: "library",
  library_detail: "library"
};
const revoked = /no native approval|native session unavailable|chat session expired|room-specific approval|untrusted pilot (?:window|caller)|no approved chat|authority unavailable|unavailable webview|caller changed|memory disabled for this conversation/i;
export function createClient(invoke, changed, clock = () => performance.now()) {
  let lease,
    session,
    generation = 0,
    expiry,
    serial = 0;
  let metrics = new Map();
  function clear() {
    generation++;
    clearTimeout(expiry);
    expiry = undefined;
    lease = undefined;
    session = undefined;
    metrics = new Map();
    changed();
  }
  async function lock() {
    const active = lease;
    clear();
    // Also invalidates an outstanding native approval ticket if the prompt has not returned yet.
    if (active) await invoke("chat_cancel", {
      lease: active
    }).catch(() => {});else await invoke("memory_lock", {}).catch(() => {});
  }
  async function open(choice) {
    const pendingLock = lock();
    const current = generation;
    await pendingLock;
    if (current !== generation) throw Error("stale");
    const issued = await invoke("chat_open", {
      room: choice.room,
      index: choice.index,
      learning: choice.learn,
      dream: choice.dream,
      library: choice.library
    });
    if (current !== generation) {
      await invoke("chat_cancel", {
        lease: issued
      }).catch(() => {});
      throw Error("stale");
    }
    lease = issued;
    try {
      const started = clock();
      const info = await invoke("dashboard_session", {
        lease: issued
      });
      if (current !== generation || issued.generation !== info.generation) throw Error("stale");
      // Subtract the descriptor round trip so UI data cannot outlive the native deadline.
      const remaining = info.remainingMs - (clock() - started);
      if (!Number.isFinite(remaining) || remaining <= 0) throw Error("expired");
      session = Object.freeze({
        ...info,
        expiresAt: Date.now() + remaining
      });
      expiry = setTimeout(() => void lock(), Math.min(remaining, 900000));
      changed();
      return session;
    } catch (e) {
      if (current === generation) await lock();
      throw e;
    }
  }
  async function call(command, args = {}) {
    if (!Object.hasOwn(domains, command) || !lease || !session?.purposes[domains[command]]) throw Error("authorization");
    const current = generation,
      request = ++serial,
      start = clock();
    let failed = false;
    try {
      const result = await invoke(command, {
        ...args,
        lease
      });
      if (current !== generation) throw Error("stale");
      return result;
    } catch (error) {
      failed = true;
      if (current !== generation) throw Error("stale");
      if (revoked.test(String(error))) {
        clear();
        throw Error("authorization");
      }
      if (/stale|changed|revision|unavailable record|record unavailable/i.test(String(error))) throw Error("changed");
      throw Error("unavailable");
    } finally {
      if (current === generation) {
        const row = metrics.get(command) || {
          count: 0,
          errors: 0,
          lastMs: 0
        };
        row.count++;
        row.errors += Number(failed);
        row.lastMs = Math.max(0, clock() - start);
        row.request = request;
        metrics.set(command, row);
      }
    }
  }
  return {
    open,
    lock,
    call,
    get session() {
      return session;
    },
    get generation() {
      return generation;
    },
    measurements: () => Array.from(metrics, ([operation, stats]) => ({
      operation,
      ...stats
    }))
  };
}
