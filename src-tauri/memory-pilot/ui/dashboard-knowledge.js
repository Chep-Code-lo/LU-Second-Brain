const kinds = ["concept", "topic", "project", "document", "knowledge-fact", "preference", "technology", "learning-goal", "problem", "solution", "error", "experience", "procedure", "hypothesis"];
const relations = ["RELATED_TO", "PART_OF", "PREREQUISITE_OF", "EXPLAINS", "DEPENDS_ON", "DERIVED_FROM", "CORRECTS", "SUPERSEDES", "CONTRADICTS", "SAME_TOPIC", "SOLVES", "OBSERVED_IN", "DOCUMENTED_BY"];
const tasks = ["summary", "consolidation", "conflict", "obsolescence", "relationship", "index-maintenance", "review-summary", "knowledge-gap"];
export async function renderKnowledge(c) {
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
    empty,
    go,
    session
  } = c;
  const meta = (p, v) => make(p, "p", v, "meta");
  const action = (data, next) => mutate("graph_change", {
    action: data
  }, next);
  function citation(p, v) {
    if (v.document) {
      meta(p, [v.name, "r" + v.revision, v.page ? t("page ", "trang ") + v.page : v.section, v.start + "–" + v.end, v.hash].filter(Boolean).join(" · "));
      btn(p, t("Open source document", "Mở tài liệu nguồn"), () => go("documents", {
        id: v.document,
        revision: v.revision
      }));
    } else meta(p, [v.event, v.memory, v.hash].filter(Boolean).join(" · "));
  }
  if (route === "documents") {
    if (params.id) {
      const d = await read("library_detail", {
        id: params.id,
        revision: Number(params.revision)
      });
      const box = card(d.name);
      meta(box, [session.room, "r" + d.revision, t("Indexed document", "Tài liệu đã lập chỉ mục")].join(" · "));
      for (const ch of d.chunks) {
        const r = make(box, "details");
        make(r, "summary", [ch.page ? t("Page ", "Trang ") + ch.page : ch.section || t("Text", "Văn bản"), ch.start + "–" + ch.end].join(" · "));
        make(r, "pre", ch.text);
        meta(r, [ch.chunk, ch.hash, ch.parser].join(" · "));
      }
      const knowledge = card(t("Extracted knowledge", "Tri thức trích xuất"));
      if (!d.candidates.length) empty(knowledge);
      for (const [id, node, label, kind, state, revision, start, end] of d.candidates) {
        const r = make(knowledge, "article", "", "record");
        make(r, "h3", label);
        meta(r, [kind, state, t("Source bytes ", "Byte nguồn ") + start + "–" + end, t("Document assertion", "Phát biểu trong tài liệu")].join(" · "));
        if (state === "pending") for (const accept of [true, false]) btn(r, accept ? t("Review source", "Duyệt nguồn") : t("Reject source", "Từ chối nguồn"), () => action({
          op: "review-source",
          id,
          revision: Number(revision),
          accept
        }));else btn(r, t("Inspect node", "Xem nút"), () => go("graph", {
          id: node
        }));
      }
      btn(box, t("Find relationship proposals", "Tìm đề xuất quan hệ"), () => action({
        op: "from-document",
        id: d.id,
        revision: Number(d.revision)
      }, "review"));
      return;
    }
    const [catalog, list] = await Promise.all([read("library_files"), read("library_list")]);
    const importBox = card(t("Import from synthetic catalog", "Nhập từ catalog tổng hợp"));
    const f = make(importBox, "div", "", "filters");
    const choice = field(f, t("Document", "Tài liệu"), "text", catalog[0], catalog);
    const revision = field(f, t("Expected revision · 0 for new", "Revision hiện tại · tài liệu mới dùng 0"), "number", "0");
    revision.min = "0";
    btn(f, t("Import or update", "Nhập hoặc cập nhật"), () => mutate("library_import", {
      file: choice.value,
      expected: Number(revision.value),
      size: 512,
      overlap: 0
    }), "primary");
    meta(importBox, t("PDF and DOCX are restricted to pinned fixtures. OCR is unavailable.", "PDF và DOCX chỉ dùng fixture đã ghim hash. Chưa có OCR."));
    const search = field(body, t("Search indexed text", "Tìm văn bản đã lập chỉ mục"), "search", params.query || "");
    c.search(search, query => go(route, {
      query
    }, false));
    if (params.query) {
      const hits = await read("library_search", {
        query: params.query
      });
      if (!hits.length) empty(body);
      for (const h of hits) {
        const p = card(h.name);
        make(p, "p", h.text);
        citation(p, h);
      }
      return;
    }
    meta(body, [session.room, list.bytes + t(" source bytes", " byte nguồn")].join(" · "));
    if (!list.documents.length) empty(body);
    for (const d of list.documents) {
      const p = card(d.name);
      row(p, d.status, "r" + d.revision);
      meta(p, [d.mime, d.parser, d.chunks + t(" chunks", " đoạn"), new Date(Number(d.updated)).toLocaleString(), d.hash].join(" · "));
      const r = make(p, "div", "", "actions");
      if (d.status === "indexed") btn(r, t("Inspect document", "Xem tài liệu"), () => go(route, {
        id: d.id,
        revision: Number(d.revision)
      }));
      for (const op of d.status === "indexed" ? ["reindex", "archive", "delete"] : ["delete"]) {
        const name = {
          reindex: t("Reindex", "Lập chỉ mục lại"),
          archive: t("Archive", "Lưu trữ"),
          delete: t("Delete", "Xóa")
        }[op];
        const apply = () => mutate("library_change", {
          id: d.id,
          revision: Number(d.revision),
          action: op
        });
        btn(r, name, op === "reindex" ? apply : () => {
          r.replaceChildren();
          btn(r, t("Confirm", "Xác nhận") + " · " + name, apply, "danger");
        });
      }
    }
    return;
  }
  if (route === "graph") {
    const filter = make(body, "div", "", "filters");
    const q = field(filter, t("Node name or alias", "Tên nút hoặc bí danh"), "search", params.query || "");
    const k = field(filter, t("Node type", "Loại nút"), "text", params.kind || "", [["", t("All types", "Mọi loại")], ...kinds]);
    c.search(q, query => go(route, {
      query,
      kind: k.value
    }, false));
    k.onchange = () => go(route, {
      query: q.value,
      kind: k.value
    }, false);
    if (!params.id) {
      const nodes = await read("graph_search", {
        query: params.query || "",
        kind: params.kind || null
      });
      if (!nodes.length) empty(body);
      for (const [id, label, type, sense] of nodes) {
        const p = make(body, "div", "", "row");
        make(p, "span", label + " · " + type + " · " + sense);
        btn(p, t("Inspect node", "Xem nút"), () => go(route, {
          ...params,
          id
        }));
      }
      return;
    }
    const n = await read("graph_node", {
      id: params.id
    });
    const detail = card(n.label);
    meta(detail, [n.kind, n.sense, n.verification, "r" + n.revision, session.room].join(" · "));
    for (const s of n.sources) {
      if (s.alias) row(detail, t("Alias", "Bí danh"), s.alias);
      citation(detail, s);
    }
    const mergeChoices = (await read("graph_search", {
      query: n.label,
      kind: n.kind
    })).filter(r => r[0] !== n.id && r[3] === n.sense);
    if (mergeChoices.length) {
      const other = field(detail, t("Compatible merge candidate", "Ứng viên gộp tương thích"), "text", mergeChoices[0][0], mergeChoices.map(r => [r[0], r[1] + " · " + r[0]]));
      btn(detail, t("Merge reviewed identities", "Gộp hai định danh đã duyệt"), () => {
        const v = mergeChoices.find(r => r[0] === other.value);
        return action({
          op: "merge",
          keep: n.id,
          revision: n.revision,
          other: v[0],
          other_revision: Number(v[4])
        });
      });
    }
    btn(detail, t("Delete node", "Xóa nút"), () => {
      const p = make(detail, "div");
      btn(p, t("Confirm deletion", "Xác nhận xóa"), () => action({
        op: "delete-node",
        id: n.id,
        revision: n.revision
      }, "graph"), "danger");
    });
    const edges = card(t("Relationships", "Quan hệ"));
    const rel = field(edges, t("Relationship filter", "Lọc quan hệ"), "text", params.relation || "", [["", t("All relationships", "Mọi quan hệ")], ...relations]);
    rel.onchange = () => go(route, {
      ...params,
      relation: rel.value
    }, false);
    const visible = n.edges.filter(e => !rel.value || e[3] === rel.value);
    if (!visible.length) empty(edges);
    for (const [id, src, dst, kind, state, rev, chunk, proposal] of visible) {
      const p = make(edges, "div", "", "record");
      make(p, "strong", kind + " · " + state);
      meta(p, [src + " → " + dst, chunk || proposal].join(" · "));
      btn(p, t("Other endpoint", "Nút ở đầu kia"), () => go(route, {
        id: src === n.id ? dst : src
      }));
      if (state === "pending") for (const accept of [true, false]) btn(p, accept ? t("Approve relationship", "Duyệt quan hệ") : t("Reject relationship", "Từ chối quan hệ"), () => action({
        op: "review-edge",
        id,
        revision: Number(rev),
        accept
      }));
      btn(p, t("Remove relationship", "Gỡ quan hệ"), () => {
        btn(p, t("Confirm removal", "Xác nhận gỡ"), () => action({
          op: "delete-edge",
          id,
          revision: Number(rev)
        }), "danger");
      });
    }
    const walk = card(t("Authorized neighborhood", "Các nút lân cận được phép"));
    const depth = field(walk, t("Depth", "Độ sâu"), "text", String(params.depth || 1), ["1", "2"]);
    btn(walk, t("Expand", "Mở rộng"), () => go(route, {
      ...params,
      depth: Number(depth.value)
    }, false));
    if (params.depth) {
      const w = await read("graph_walk", {
        id: n.id,
        limits: {
          depth: params.depth,
          nodes: 64,
          edges: 128,
          items: 12,
          budget: 4096
        },
        relation: rel.value || null
      });
      for (const v of w.nodes) {
        const p = make(walk, "div", "", "row");
        make(p, "span", v.label + " · " + v.kind);
        btn(p, t("Inspect", "Chi tiết"), () => go(route, {
          id: v.id
        }));
      }
      for (const e of w.edges) {
        const p = make(walk, "details");
        make(p, "summary", e.relation + " · " + e.verification);
        meta(p, e.src + " → " + e.dst);
        if (e.proof.document) citation(p, e.proof);else meta(p, e.proof.reviewed_dream);
      }
    }
    return;
  }
  const panel = await read("dream_panel");
  const settings = card(t("Dreaming schedule", "Lịch Dreaming"));
  meta(settings, [session.owner, panel.room, new Date(session.expiresAt).toLocaleTimeString()].join(" · "));
  const f = make(settings, "div", "", "filters");
  const mode = field(f, t("Mode", "Chế độ"), "text", panel.mode, ["off", "manual", "idle", "scheduled"]);
  const task = field(f, t("Task", "Tác vụ"), "text", panel.task, tasks);
  const interval = field(f, t("Interval in minutes", "Khoảng cách (phút)"), "number", String(Number(panel.interval) / 60000));
  interval.min = "1";
  interval.max = "1440";
  btn(f, t("Save schedule", "Lưu lịch"), () => mutate("dream_settings", {
    mode: mode.value,
    task: task.value,
    interval: Number(interval.value) * 60000
  }));
  btn(settings, t("Disable Dreaming", "Tắt Dreaming"), () => mutate("dream_settings", {
    mode: "off",
    task: panel.task,
    interval: Number(panel.interval)
  }));
  if (panel.mode === "manual") {
    let key;
    btn(settings, t("Run now", "Chạy ngay"), async () => {
      key ??= crypto.randomUUID();
      await read("dream_enqueue", {
        task: task.value,
        key
      });
      await mutate("dream_pulse", {});
    });
  }
  if (["idle", "scheduled"].includes(panel.mode)) {
    row(settings, t("Next eligible time", "Thời điểm đủ điều kiện"), new Date(Number(panel.next)).toLocaleString());
    // A visible, authorized center can pulse; leaving this view cancels the timer.
    let pending = false;
    const timer = setInterval(async () => {
      if (!c.valid() || pending || c.doc.hidden) return;
      pending = true;
      try {
        await read("dream_pulse");
        if (c.valid()) c.render();
      } catch {} finally {
        pending = false;
      }
    }, 5000);
    c.onDispose(() => clearInterval(timer));
  }
  make(settings, "p", t("Scheduled work depends on an open authorized pilot view. Closing it stops dashboard wakes.", "Lịch cần một giao diện pilot đang mở và có quyền. Đóng mục này sẽ ngắt các nhịp đánh thức từ dashboard."));
  meta(settings, [panel.budget.workers + t(" worker", " worker"), panel.budget.records + t(" records", " bản ghi"), panel.budget.candidates + t(" proposals", " đề xuất"), panel.budget.milliseconds + " ms"].join(" · "));
  const jobs = card(t("Jobs", "Công việc"));
  if (!panel.jobs.length) empty(jobs);
  for (const j of panel.jobs) {
    const p = make(jobs, "article", "", "record");
    make(p, "strong", j.task + " · " + j.state);
    meta(p, [j.reason, j.processed + t(" processed", " đã xử lý"), j.generated + t(" proposals", " đề xuất"), j.started > 0 ? new Date(Number(j.started)).toLocaleString() : ""].filter(Boolean).join(" · "));
    for (const op of {
      queued: ["pause", "cancel"],
      running: ["pause", "cancel"],
      paused: ["resume", "cancel"],
      "retry-wait": ["retry", "cancel"],
      "blocked-authorization": ["resume", "cancel"],
      failed: ["retry"]
    }[j.state] || []) {
      btn(p, {
        pause: t("Pause", "Tạm dừng"),
        resume: t("Resume", "Tiếp tục"),
        retry: t("Retry", "Thử lại"),
        cancel: t("Cancel", "Hủy")
      }[op], async () => {
        await read("dream_control", {
          id: j.id,
          revision: Number(j.revision),
          action: op
        });
        if (["resume", "retry"].includes(op)) await read("dream_pulse");
        c.render();
      });
    }
  }
  const proposals = card(t("Dreaming proposals", "Đề xuất Dreaming"));
  if (!panel.proposals.length) empty(proposals);
  for (const v of panel.proposals) {
    const p = make(proposals, "div", "", "row");
    make(p, "strong", v.kind + " · " + v.state);
    meta(p, v.reason);
    if (v.state === "pending") btn(p, t("Open review", "Mở hàng chờ duyệt"), () => go("review", {
      page: {
        class: "dream"
      }
    }));
    if (v.state === "accepted" && v.kind === "relationship" && session.purposes.library) btn(p, t("Propose graph relationship", "Đề xuất quan hệ đồ thị"), () => action({
      op: "dream",
      proposal: v.id
    }, "review"));
  }
}
