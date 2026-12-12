const classes = ["fact", "semantic", "preference", "decision", "goal", "error", "solution", "procedure", "hypothesis", "correction", "summary", "experience", "knowledge"];
const states = ["active", "verified", "pending", "conflict", "obsolete", "superseded"];
const observations = {
  problem: ["Problem", "Vấn đề"],
  environment: ["Environment", "Môi trường"],
  outcome: ["Observed outcome", "Kết quả quan sát"],
  approach: ["Approach", "Cách xử lý"],
  category: ["Error category", "Loại lỗi"],
  symptom: ["Observed error", "Lỗi quan sát"],
  possible_cause: ["Possible cause", "Giả thuyết nguyên nhân"],
  confirmed_cause: ["Confirmed cause", "Nguyên nhân đã xác nhận"],
  proposed_fix: ["Proposed solution", "Giải pháp đề xuất"],
  confirmed_fix: ["Confirmed solution", "Giải pháp đã xác nhận"],
  validation: ["Validation evidence", "Bằng chứng kiểm tra"],
  constraints: ["Constraints", "Ràng buộc"],
  applicability: ["Applicability", "Phạm vi áp dụng"],
  unsuccessful: ["Unsuccessful attempts", "Cách đã thử"],
  limitations: ["Limitations", "Giới hạn"]
};
const when = v => Number(v) > 0 ? new Date(Number(v)).toLocaleString() : "—";
const scopes = s => [s.owner, s.room, ...Object.values(s.scope).filter(Boolean)].join(" · ");
export async function renderData(c) {
  const {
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
    session
  } = c;
  const actions = p => make(p, "div", "", "actions"),
    meta = (p, v) => make(p, "p", v, "meta");
  const ref = v => ({
    id: v.id,
    revision: Number(v.revision)
  });
  const pass = (p, text) => make(p, "span", text, "tag");
  function stateName(st) {
    return {
      verified: t("Confirmed", "Đã xác nhận"),
      active: t("Unverified", "Chưa xác minh"),
      pending: t("Pending", "Chờ duyệt"),
      conflict: t("Conflicting", "Mâu thuẫn"),
      obsolete: t("Obsolete", "Lỗi thời"),
      superseded: t("Superseded", "Đã thay thế")
    }[st] || st;
  }
  async function inspectReview(item, parent) {
    parent.replaceChildren();
    let detail, apply;
    if (item.channel === "learning") {
      detail = await read("dashboard_learning", ref(item));
      if (!detail) throw Error("changed");
      make(parent, "p", detail.input.statement);
      meta(parent, [detail.verification, detail.source.id, detail.source.digest].join(" · "));
      const prior = detail.input.target || detail.previous && {
        id: detail.previous,
        revision: Number(detail.previous_revision)
      };
      if (prior) {
        const record = await read("dashboard_memory", ref(prior));
        row(parent, t("Existing statement", "Nội dung hiện tại"), record.content);
      }
      apply = accept => mutate("learning_review", {
        ...ref(item),
        accept
      });
      btn(parent, t("Edit candidate", "Sửa đề xuất"), () => go("learning", {
        event: item.id,
        revision: item.revision
      }));
    } else if (item.channel === "memory") {
      detail = await read("dashboard_memory", ref(item));
      make(parent, "p", detail.content);
      meta(parent, JSON.stringify(detail.sources));
      apply = accept => mutate(accept ? "chat_confirm" : "chat_forget", ref(item));
    } else if (item.channel === "dream") {
      detail = await read("dream_inspect", {
        id: item.id
      });
      make(parent, "p", detail.preview);
      meta(parent, detail.verification);
      for (const e of detail.evidence) meta(parent, [e.event, e.revision, e.verification, e.digest].join(" · "));
      apply = accept => mutate("dream_review", {
        ...ref(item),
        accept
      });
    } else if (item.channel === "document" || item.channel === "graph") {
      const edge = item.channel === "graph";
      detail = await read("dashboard_library_evidence", {
        ...ref(item),
        edge
      });
      make(parent, "p", detail.label);
      meta(parent, [detail.kind, detail.verification].join(" · "));
      const proof = detail.proof;
      if (proof.document) {
        meta(parent, [proof.name, "r" + proof.revision, proof.hash, proof.start + "–" + proof.end].join(" · "));
        make(parent, "pre", proof.text);
      } else meta(parent, proof.reviewed_dream);
      apply = accept => mutate("graph_change", {
        action: {
          op: edge ? "review-edge" : "review-source",
          ...ref(item),
          accept
        }
      });
    }
    if (!apply) return;
    const bar = actions(parent);
    btn(bar, t("Confirm", "Xác nhận"), () => apply(true), "primary");
    btn(bar, item.channel === "memory" ? t("Discard candidate", "Xóa đề xuất") : t("Reject", "Từ chối"), () => apply(false), "danger");
  }
  function feedRows(parent, rows, review = false) {
    if (!rows.length) empty(parent);
    for (const v of rows) {
      const box = make(parent, "article", "", "record");
      pass(box, v.channel + " · " + v.action);
      make(box, "h3", v.label || v.id);
      meta(box, [v.state, "r" + v.revision, when(v.stamp), v.source, v.sourceRevision && "r" + v.sourceRevision].filter(Boolean).join(" · "));
      if (review) {
        meta(box, scopes(session));
        if (v.existing) meta(box, t("Existing record · ", "Bản ghi liên quan · ") + v.existing);
        const evidence = make(box, "div");
        btn(box, t("Inspect and review", "Xem chứng cứ và duyệt"), () => inspectReview(v, evidence));
      }
    }
  }
  if (route === "overview") {
    const counts = await read("dashboard_overview");
    const grid = make(body, "div", "", "grid metrics");
    const cards = [[t("Active memories", "Bộ nhớ đang hoạt động"), counts.memories, "memory"], [t("Confirmed knowledge", "Tri thức đã xác nhận"), counts.learning?.confirmed, "learning"], [t("Pending learning", "Chờ duyệt học tập"), counts.learning?.pending, "review"], [t("Learning conflicts", "Mâu thuẫn"), counts.learning?.conflicts, "review"], [t("Experiences", "Kinh nghiệm"), counts.learning?.experiences, "experiences"], [t("Documents", "Tài liệu"), counts.library?.documents, "documents"], [t("Reviewed nodes", "Nút đã duyệt"), counts.library?.nodes, "graph"], [t("Reviewed edges", "Cạnh đã duyệt"), counts.library?.edges, "graph"]];
    for (const [name, value, target] of cards) {
      const panel = make(grid, "div", "", "metric");
      make(panel, "span", name);
      if (value == null) {
        make(panel, "small", t("Permission required", "Cần cấp quyền"));
      } else {
        make(panel, "strong", value);
        btn(panel, t("Open", "Mở") + " · " + name, () => go(target));
      }
    }
    const scopeBox = card(t("Active workspace", "Không gian đang mở"));
    meta(scopeBox, scopes(session));
    const queue = card(t("Dreaming queue", "Hàng đợi Dreaming"));
    if (counts.dream === null) empty(queue, t("Dream permission required.", "Cần quyền Dream."));else if (!counts.dream.length) empty(queue);else for (const [k, v] of counts.dream) row(queue, k, v);
    const latest = await read("dashboard_feed", {
      kind: "activity",
      page: {}
    });
    const box = card(t("Recent activity", "Hoạt động gần đây"));
    feedRows(box, latest.rows.slice(0, 4));
    if (counts.learning) {
      const recent = card(t("Recently reviewed knowledge", "Tri thức vừa được duyệt"));
      const reviewed = counts.learning.recent || [];
      if (!reviewed.length) empty(recent);
      for (const [topic, decision, stamp] of reviewed) row(recent, topic, [decision, when(stamp)].join(" · "));
    }
    return;
  }
  if (route === "memory") {
    if (params.id) {
      const v = await read("dashboard_memory", {
        id: params.id,
        revision: params.revision
      });
      const box = card(v.title);
      pass(box, stateName(v.status));
      make(box, "p", v.content);
      meta(box, [v.class, "r" + v.revision, when(v.updated), scopes(session)].join(" · "));
      const provenance = card(t("Source evidence", "Chứng cứ nguồn"));
      for (const r of v.sources) meta(provenance, r.join(" · "));
      if (!v.sources.length) empty(provenance, t("No current-room references.", "Không có tham chiếu trong phòng này."));
      const versions = card(t("Version history", "Lịch sử phiên bản"));
      for (const [revision, at] of v.versions) row(versions, "r" + revision, when(at));
      if (!v.versions.length) empty(versions);
      const bar = actions(box);
      if (v.editable && v.status === "verified" && session.purposes.index) {
        const note = field(box, t("Corrected statement", "Nội dung chỉnh sửa"), "textarea", v.content);
        btn(box, t("Submit correction for review", "Gửi chỉnh sửa để duyệt"), () => mutate("chat_correct", {
          ...ref(v),
          content: note.value
        }, "review"), "primary");
      }
      if (["active", "verified"].includes(v.status)) btn(bar, v.pinned ? t("Unpin", "Bỏ ghim") : t("Pin", "Ghim"), () => mutate("chat_pin", {
        ...ref(v),
        pinned: !v.pinned
      }, "memory"));
      if (v.editable && ["pending", "conflict"].includes(v.status)) btn(bar, t("Review candidate", "Duyệt đề xuất"), () => go("review"));
      btn(bar, t("Delete memory", "Xóa bộ nhớ"), () => {
        const label = t("Confirm deletion", "Xác nhận xóa");
        bar.replaceChildren();
        btn(bar, label, () => mutate("chat_forget", ref(v), "memory"), "danger");
      });
      return;
    }
    const p = params.page || {},
      filters = make(body, "div", "", "filters");
    const set = (k, v) => go("memory", {
      page: {
        ...p,
        [k]: v,
        offset: 0,
        head: null
      }
    }, false);
    const query = field(filters, t("Search memories", "Tìm bộ nhớ"), "search", p.query || "");
    c.search(query, v => set("query", v));
    const cls = field(filters, t("Type", "Loại"), "text", p.class || "", [["", t("All types", "Mọi loại")], ...classes]);
    cls.onchange = () => set("class", cls.value);
    const status = field(filters, t("Verification", "Xác minh"), "text", p.status || "", [["", t("All states", "Mọi trạng thái")], ...states.map(s => [s, stateName(s)])]);
    status.onchange = () => set("status", status.value);
    for (const [key, name] of [["since", t("From", "Từ ngày")], ["until", t("Through", "Đến ngày")]]) {
      const date = field(filters, name, "date", p[key] ? new Date(p[key]).toISOString().slice(0, 10) : "");
      date.onchange = () => set(key, date.value ? Date.parse(date.value) + (key === "until" ? 86399999 : 0) : 0);
    }
    meta(filters, scopes(session));
    btn(filters, t("Change authorized scope", "Đổi phạm vi được phép"), () => go("privacy"));
    meta(body, t("Quarantined records are excluded from this view.", "Mục đang cách ly được loại khỏi danh sách này."));
    const result = await read("dashboard_memories", {
      page: p
    });
    if (!result.rows.length) empty(body);
    for (const m of result.rows) {
      const r = make(body, "article", "", "row");
      const detail = make(r, "div");
      make(detail, "strong", m.title);
      meta(detail, [m.class, stateName(m.status), when(m.updated)].join(" · "));
      btn(r, t("Details", "Chi tiết"), () => go(route, ref(m)));
    }
    pages(p, result);
    return;
  }
  if (route === "review" || route === "activity") {
    const p = params.page || {};
    const list = field(body, t("Data source", "Nguồn dữ liệu"), "text", p.class || "", [["", t("All permitted sources", "Mọi nguồn được phép")], "memory", ...(session.purposes.learn ? ["learning"] : []), ...(session.purposes.dream ? ["dream"] : []), ...(session.purposes.library ? ["document", "graph"] : [])]);
    list.onchange = () => go(route, {
      page: {
        class: list.value
      }
    }, false);
    const answer = await read("dashboard_feed", {
      kind: route,
      page: p
    });
    feedRows(body, answer.rows, route === "review");
    pages(p, answer);
    return;
  }
  if (route === "experiences" || route === "learning") {
    const panel = await read("learning_panel");
    const box = card(t("Learning mode", "Chế độ học"));
    const mode = field(box, t("Mode", "Chế độ"), "text", panel.mode, ["off", "manual", "passive", "review"]);
    btn(box, t("Save mode", "Lưu chế độ"), () => mutate("learning_settings", {
      next: mode.value
    }));
    meta(box, scopes(session));
    const experience = route === "experiences";
    if (panel.mode !== "off") {
      const form = card(experience ? t("Record an observation", "Ghi nhận quan sát") : t("New learning entry", "Tạo mục học tập"));
      const f = make(form, "div", "", "form");
      const kind = field(f, t("Classification", "Phân loại"), "text", experience ? "experience" : "explicit", experience ? ["experience", "error", "solution"] : ["explicit", "knowledge", "preference", "decision", "hypothesis", "feedback"]);
      const topic = field(f, t("Topic", "Chủ đề")),
        statement = field(f, t("Statement", "Nội dung"), "textarea");
      const obs = {};
      if (experience) for (const [k, n] of Object.entries(observations)) obs[k] = field(f, t(...n));
      const reaction = experience ? null : field(f, t("Feedback reaction", "Loại phản hồi"), "text", "helpful", ["helpful", "unhelpful", "positive", "negative", "partial", "correction"]);
      if (reaction) {
        reaction.parentElement.hidden = kind.value !== "feedback";
        kind.onchange = () => {
          reaction.parentElement.hidden = kind.value !== "feedback";
        };
      }
      let requestKey, lastBody;
      btn(f, t("Submit for learning", "Gửi vào sổ học tập"), () => {
        const input = {
          kind: kind.value,
          topic: topic.value,
          statement: statement.value,
          observation: experience ? Object.fromEntries(Object.entries(obs).map(([k, v]) => [k, v.value])) : null,
          reaction: kind.value === "feedback" ? reaction.value : null
        };
        const fingerprint = JSON.stringify(input);
        if (fingerprint !== lastBody) {
          lastBody = fingerprint;
          requestKey = crypto.randomUUID();
        }
        return mutate("learning_submit", {
          input,
          key: requestKey
        });
      }, "primary");
    }
    const list = panel.events.filter(e => !experience || ["experience", "error", "solution"].includes(e.input.kind));
    const selected = params.event ? [await read("dashboard_learning", {
      id: params.event,
      revision: params.revision
    })] : list;
    const offset = params.offset || 0;
    if (!selected.length) empty(body);
    for (const e of selected.slice(offset, offset + 12)) {
      const b = card(e.input.topic);
      pass(b, e.input.kind + " · " + e.state + " · " + e.verification);
      make(b, "p", e.input.statement);
      if (e.input.reaction) row(b, t("Feedback", "Phản hồi"), e.input.reaction);
      for (const [k, v] of Object.entries(e.input.observation || {})) if (v && observations[k]) row(b, t(...observations[k]), v);
      meta(b, [e.source.role, e.source.id, "r" + e.source.revision, e.source.digest].join(" · "));
      for (const a of e.audit.slice(-4)) meta(b, [a[1], a[2], when(a[3])].join(" · "));
      if (panel.mode !== "off" && ["pending", "conflict", "confirmed"].includes(e.state) && e.knowledge_status !== "superseded") {
        const edit = field(b, t("Edited statement", "Nội dung sửa"), "textarea", e.input.statement);
        btn(b, t("Submit revision", "Gửi revision"), () => mutate("learning_amend", {
          ...ref(e),
          input: e.state === "confirmed" ? {
            kind: "correction",
            topic: e.input.topic,
            statement: edit.value,
            target: {
              id: e.memory,
              revision: e.memory_revision
            }
          } : {
            ...e.input,
            statement: edit.value
          }
        }));
        if (e.state !== "confirmed") btn(b, t("Open review", "Mở hàng chờ duyệt"), () => go("review", {
          page: {
            class: "learning"
          }
        }));
      }
    }
    if (offset > 0) btn(body, t("Previous", "Trước"), () => go(route, {
      offset: offset - 12
    }, false));
    if (selected.length > offset + 12) btn(body, t("More events", "Xem tiếp"), () => go(route, {
      offset: offset + 12
    }, false));
    return;
  }
  if (route === "performance") {
    const box = card(t("Session measurements", "Số đo trong phiên"));
    make(box, "p", t("Elapsed client-to-IPC round trips for this dashboard session.", "Thời gian từ dashboard đến IPC và nhận kết quả trong phiên hiện tại."));
    const measures = c.metrics();
    for (const m of measures) row(box, m.operation, [m.count + t(" calls", " lượt"), m.lastMs.toFixed(1) + " ms", m.errors + t(" errors", " lỗi")].join(" · "));
    if (!measures.length) empty(box);
    if (session.purposes.dream) {
      const v = await read("dream_panel");
      const jobs = card(t("Dreaming jobs", "Công việc Dreaming"));
      row(jobs, t("Queued in latest job window", "Đang chờ trong danh sách gần nhất"), v.jobs.filter(j => j.state === "queued").length);
      for (const j of v.jobs.filter(j => Number(j.started) > 0 && Number(j.ended) >= Number(j.started)).slice(0, 4)) row(jobs, j.task, Number(j.ended) - Number(j.started) + " ms");
    }
    const local = card(t("Phase 8A offline measurement", "Phép đo ngoại tuyến Phase 8A"));
    row(local, t("Embedding output", "Đầu ra embedding"), "384 · float32 · L2");
    row(local, t("Measured backend", "Backend đã đo"), "ONNX Runtime · CPU");
    const h = card(t("Historical synthetic benchmark · Phase 6", "Benchmark tổng hợp lịch sử · Phase 6"));
    row(h, t("Hybrid retrieval p95", "Truy xuất kết hợp p95"), "44.34 ms");
    row(h, t("Foreground to Dreaming pause p95", "Tín hiệu đến khi Dreaming tạm dừng p95"), "22.74 ms");
    meta(h, t("100,000 nodes · 300,000 edges", "100.000 nút · 300.000 cạnh"));
    empty(body, t("GPU, process RAM, database bytes, cache counters and indexing latency are unavailable in this view.", "Mục này chưa đo GPU, RAM tiến trình, dung lượng database, cache và độ trễ lập chỉ mục."));
    return;
  }
  if (route === "backup") {
    const b = card(t("Partition backup and restore", "Sao lưu và phục hồi partition"));
    pass(b, "DISABLED");
    make(b, "p", t("A partition can contain several rooms. The v5 snapshot contract cannot authorize a room-specific export or restore.", "Một partition có thể chứa nhiều phòng. Contract snapshot v5 chưa cấp phép export hoặc restore theo phòng."));
    row(b, t("Current schema", "Schema hiện tại"), session?.schema ?? t("Authorization required", "Cần cấp quyền"));
    row(b, t("Supported dashboard scope", "Phạm vi sao lưu qua dashboard"), t("None", "Chưa có"));
    make(b, "p", t("Recovery requires a matching witness, head and tombstones. In-place schema downgrade is unsupported.", "Phục hồi cần witness, head và tombstone khớp. Chưa hỗ trợ hạ schema tại chỗ."));
    for (const name of [t("Back up", "Sao lưu"), t("Restore", "Phục hồi")]) make(b, "button", name).disabled = true;
    return;
  }
  if (route === "settings") {
    const b = card(t("Models and embeddings", "Model và embedding"));
    for (const key of [t("Main chat model", "Model hội thoại"), t("Extraction model", "Model trích xuất"), t("Summarization model", "Model tóm tắt"), t("Embedding model", "Model embedding")]) row(b, key, "NOT_CONFIGURED");
    const lab = card(t("Offline evaluation configuration", "Cấu hình đánh giá ngoại tuyến"));
    row(lab, t("Verified in the isolated lab", "Đã xác minh tại lab cách ly"), "Qwen2.5-1.5B-Instruct · PyTorch CPU");
    row(lab, t("Encoder", "Bộ mã hóa"), "multilingual-e5-small · ONNX CPU · 614241f");
    row(lab, t("Semantic index", "Chỉ mục semantic"), t("Synthetic SQLite · exact cosine · 512-source limit", "SQLite tổng hợp · cosine chính xác · tối đa 512 nguồn"));
    row(lab, t("Dashboard inference", "Suy luận tại dashboard"), t("Unavailable · evaluation harness only", "Chưa khả dụng · chỉ có trong harness đánh giá"));
    row(b, t("Protected processing", "Xử lý dữ liệu được bảo vệ"), t("Local synthetic pilot", "Pilot tổng hợp cục bộ"));
    row(b, t("Evidence budget range", "Khoảng ngân sách chứng cứ"), "128–4096");
    row(b, t("Dreaming worker limit", "Giới hạn worker Dreaming"), "1");
    make(b, "p", t("Local and remote mocks are available in the synthetic chat inspector. Model installation and external inference are unavailable here.", "Inspector hội thoại có mock local và remote. Mục này chưa hỗ trợ cài model hoặc suy luận qua mạng."));
    return;
  }
  if (route === "health") {
    const box = card(t("Session diagnostics", "Chẩn đoán phiên"));
    if (session) {
      const s = await read("dashboard_session");
      row(box, t("Repository / schema", "Repository / schema"), "SQLite · v" + s.schema);
      row(box, t("FTS5 index registered", "Chỉ mục FTS5 đã đăng ký"), s.fts ? "PASS" : "NOT_VERIFIED");
      row(box, t("Native authority", "Quyền native"), "PASS");
      for (const [k, v] of Object.entries(s.purposes)) row(box, k, v ? t("Authorized", "Đã cấp quyền") : t("Permission required", "Cần cấp quyền"));
    } else empty(box, t("Repository diagnostics require session access.", "Chẩn đoán repository cần quyền phiên."));
    const gates = card(t("Validation and availability", "Trạng thái xác minh"));
    for (const [k, v] of [["WebView2", "HOLD"], [t("Production integration", "Tích hợp production"), "NOT_READY"], [t("Encryption", "Mã hóa"), "NOT_READY"], [t("Model inference", "Suy luận model"), "NOT_RUN"], [t("Semantic quality", "Chất lượng semantic"), "NOT_VERIFIED"], [t("Phase 3 historical acceptance", "Nghiệm thu Phase 3 lịch sử"), "PARTIAL"]]) row(gates, k, v);
    row(gates, t("Document parsers", "Parser tài liệu"), t("Fixed TXT, Markdown, source, PDF and DOCX catalog", "Catalog cố định gồm TXT, Markdown, source, PDF và DOCX"));
    return;
  }
}
