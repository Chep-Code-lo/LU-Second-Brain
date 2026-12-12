/** Native-only Manual-first client. Tokens and protected results live in memory
 * for one approved window/context lifetime; no provider, URL, model or storage
 * adapter is accepted here. Renderer context is a revocation hint, not identity.
 */
export interface BrainScope { project: string; label: string }
export interface BrainStatus {
  available: boolean; locked: boolean; reason: string; identityMode: 'local-device-only'; profile: 'manual-first-c'
  scope: BrainScope | null; generation: number | null
  capabilities: { manualCrud: boolean; review: boolean; lexicalSearch: boolean; semanticSearch: false; documents: boolean; graph: boolean; protectedInference?: boolean; protectedNetworkBlocked?: boolean }
}
export interface NativeMemory {
  id: string; title: string; content: string; kind: string; revision: number; status: string
  sensitive: boolean; created: number; updated: number
}
export interface QuoteSource { conversationId: string; messageId: string; revision: number; digest: string }
export interface EncryptedSnapshot { id: string; head: string; fresh: boolean }
export interface SnapshotCompletion { id: string; locked: true }
export interface NativeDocument {
  id: string; name: string; revision: number; mime: string; hash: string; bytes: number; parser: string; status: string; chunks: number
}
export interface DocumentCitation {
  document: string; name: string; revision: number; chunk: string; start: number; end: number; section: string; page: number | null
  hash: string; text: string; parser: string
}
export interface DocumentCandidate { id: string; node: string; label: string; kind: string; state: string; revision: number; start: number; end: number }
export interface DocumentDetail { id: string; name: string; revision: number; chunks: DocumentCitation[]; candidates: DocumentCandidate[] }
export interface NativeSelection { selectionId: string; name: string; mime: string; bytes: number; digest: string; expiresInMs: number }
export interface GraphSummary { id: string; label: string; kind: string; sense: string; revision: number }
export interface GraphEdge { id: string; src: string; dst: string; kind: string; state: string; revision: number }
export interface GraphNode extends GraphSummary { sources: string[]; edges: GraphEdge[]; verification: string }
export interface GraphWalk { nodes: GraphSummary[]; edges: GraphEdge[] }
export interface NativeMaintenance { memories: number; documents: number; chunks: number }
export type NativeGraphAction = { op: 'review-source' | 'review-edge'; id: string; revision: number; accept: boolean }
  | { op: 'from-document' | 'delete-node' | 'delete-edge'; id: string; revision: number }
export interface MemorySource {
  id: string; revision: number; evidence: { actor: string; evidence: string; revision: number; at: number }[]
  chatSource?: QuoteSource & { trust: 'user-supplied' }
}
interface Lease { token: string; generation: number }
interface Unlock { lease: Lease; scope: BrainScope; expiresInMs: number }
export interface BrainSession { unlocked: boolean; scope: BrainScope | null; remainingMs: number }
export interface BrainTransport {
  invoke(command: string, args: { request: Record<string, unknown> }): Promise<unknown>
  listenInvalidated?(handler: (metadata?: unknown) => void): Promise<() => void>
}
const PREFIX = 'second_brain_'
const stale = () => new Error('Second Brain access changed or expired. Unlock again.')
function obj(value: unknown): Record<string, unknown> {
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('Invalid native Second Brain response')
  return value as Record<string, unknown>
}
function str(value: unknown, max = 512): string {
  if (typeof value !== 'string' || value.length > max || value.includes('\0')) throw new Error('Invalid native Second Brain text')
  return value
}
function num(value: unknown): number {
  if (typeof value !== 'number' || !Number.isSafeInteger(value) || value < 0) throw new Error('Invalid native Second Brain revision')
  return value
}
function flag(value: unknown): boolean {
  if (typeof value !== 'boolean') throw new Error('Invalid native Second Brain availability')
  return value
}
function snapshotId(value: unknown): string {
  if (typeof value !== 'string' || !/^[0-9a-f]{32}$/.test(value)) throw stale()
  return value
}
function snapshot(value: unknown): EncryptedSnapshot {
  const v = obj(value), head = str(v.head, 36)
  if (!/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(head)) throw stale()
  return { id: snapshotId(v.id), head, fresh: flag(v.fresh) }
}
function uuid(value: unknown): string {
  const result = str(value, 36)
  if (!/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(result)) throw stale()
  return result
}
function digest(value: unknown): string {
  if (typeof value !== 'string' || !/^[0-9a-f]{64}$/.test(value)) throw stale()
  return value
}
function storedNumber(value: unknown): number {
  if (typeof value !== 'string' || !/^(0|[1-9][0-9]{0,15})$/.test(value)) throw stale()
  return num(Number(value))
}
function array<T>(value: unknown, max: number, parse: (item: unknown) => T): T[] {
  if (!Array.isArray(value) || value.length > max) throw stale()
  return value.map(parse)
}
function document(value: unknown): NativeDocument {
  const v = obj(value)
  if (v.status !== 'indexed' && v.status !== 'archived') throw stale()
  return { id: digest(v.id), name: str(v.name), revision: storedNumber(v.revision), mime: str(v.mime, 128), hash: digest(v.hash),
    bytes: storedNumber(v.bytes), parser: str(v.parser), status: v.status, chunks: storedNumber(v.chunks) }
}
function citation(value: unknown): DocumentCitation {
  const v = obj(value), start = num(v.start), end = num(v.end)
  if (end < start) throw stale()
  return { document: digest(v.document), name: str(v.name), revision: num(v.revision), chunk: digest(v.chunk), start, end,
    section: str(v.section), page: v.page === null ? null : num(v.page), hash: digest(v.hash), text: str(v.text, 128 * 1024), parser: str(v.parser) }
}
function graphRow(value: unknown): GraphSummary {
  const v = array(value, 5, item => str(item))
  if (v.length !== 5) throw stale()
  return { id: digest(v[0]), label: str(v[1], 360), kind: str(v[2], 64), sense: str(v[3], 120), revision: storedNumber(v[4]) }
}
function graphSummary(value: unknown): GraphSummary {
  const v = obj(value)
  return { id: digest(v.id), label: str(v.label, 360), kind: str(v.kind, 64), sense: str(v.sense, 120), revision: num(v.revision) }
}
function edgeRow(value: unknown): GraphEdge {
  const row = array(value, 8, item => str(item))
  if (row.length !== 8 || !['pending', 'reviewed'].includes(row[4])) throw stale()
  return { id: digest(row[0]), src: digest(row[1]), dst: digest(row[2]), kind: str(row[3], 64), state: row[4], revision: storedNumber(row[5]) }
}
function boundedEvidence(value: unknown): string {
  // Evidence is display-only text. Never interpret a field as a URL, script,
  // filesystem path, native authorization, model prompt or tool instruction.
  const visit = (v: unknown, depth: number): void => {
    if (depth > 6) throw stale()
    if (v === null || typeof v === 'boolean') return
    if (typeof v === 'string') { str(v, 2048); return }
    if (typeof v === 'number') { num(v); return }
    if (Array.isArray(v)) { if (v.length > 128) throw stale(); v.forEach(item => visit(item, depth + 1)); return }
    const item = obj(v), entries = Object.entries(item)
    if (entries.length > 32) throw stale()
    entries.forEach(([key, item]) => { str(key, 80); visit(item, depth + 1) })
  }
  visit(value, 0)
  const result = JSON.stringify(value)
  if (result.length > 16 * 1024) throw stale()
  return result
}
function scope(value: unknown): BrainScope {
  const v = obj(value)
  return { project: str(v.project, 120), label: str(v.label, 128) }
}
function memory(value: unknown): NativeMemory {
  const v = obj(value)
  return { id: str(v.id, 120), title: str(v.title), content: str(v.content, 32_000), kind: str(v.kind, 48),
    revision: num(v.revision), status: str(v.status, 32), sensitive: flag(v.sensitive), created: num(v.created), updated: num(v.updated) }
}
const parseContext = (value: unknown) => array(value, 6, raw => {
      const v = obj(raw)
      if (v.kind !== 'document' && v.kind !== 'memory' && v.kind !== 'relation') throw stale()
      const document = v.kind === 'relation' ? `Document ${digest(v.document)} (revision ${num(v.document_revision)}) / ` : ''
      const citation = v.kind === 'memory' ? '' : document + digest(v.chunk) + ' / ' + digest(v.hash) + ' / byte ' + num(v.start)
      return { kind: v.kind, source: str(v.source), revision: num(v.revision), excerpt: str(v.excerpt, 480), citation }
    })

function status(value: unknown): BrainStatus {
  const v = obj(value), c = obj(v.capabilities)
  if (v.identityMode !== 'local-device-only' || v.profile !== 'manual-first-c' || c.semanticSearch !== false) {
    throw new Error('Unsupported native Second Brain profile')
  }
  return { available: flag(v.available), locked: flag(v.locked), reason: str(v.reason, 1024), identityMode: v.identityMode, profile: v.profile,
    scope: v.scope === null ? null : scope(v.scope), generation: v.generation === null ? null : num(v.generation),
    capabilities: { manualCrud: flag(c.manualCrud), review: flag(c.review), lexicalSearch: flag(c.lexicalSearch), semanticSearch: false, documents: flag(c.documents), graph: flag(c.graph), ...(c.protectedInference === true ? { protectedInference: true } : {}), ...(c.protectedNetworkBlocked === true ? { protectedNetworkBlocked:true } : {}) } }
}

export function createSecondBrainClient(transport: BrainTransport, boundary: () => string, clock = Date.now) {
  let epoch = 0, lease: Lease | null = null, bound = '', until = 0, activeScope: BrainScope | null = null
  let snapshotAction: object | null = null
  let lastGeneration: number | null = null
  let pendingUnlock: { previousGeneration: number | null } | null = null
  let timer: ReturnType<typeof setTimeout> | undefined, stopEvents: (() => void) | undefined
  let sourceRevision = 0
  const sourceWrites = new Set(['create', 'update', 'delete', 'document_change', 'document_import', 'review', 'graph_change', 'forget_conversation', 'suggest_turn'])
  const changed = new Set<() => void>()
  const signal = () => changed.forEach(fn => fn())
  const dispatch = (name: string, request: Record<string, unknown> = {}) => transport.invoke(PREFIX + name, { request })
  const clear = () => {
    epoch++; lease = null; until = 0; activeScope = null; bound = ''; pendingUnlock = null
    if (timer) clearTimeout(timer)
    timer = undefined; signal()
  }
  const invalidate = () => { snapshotAction = null; clear() }
  // A snapshot operation consumes its native grant and emits invalidation. The
  // event still clears all protected reads immediately; only an opaque action
  // completion may survive it. Explicit lock/context/unlock/dispose cancels that
  // completion as well. The native adapter rechecks its own delivery stamp.
  const nativeInvalidated = (metadata?: unknown) => {
    const through = metadata && typeof metadata === 'object' && !Array.isArray(metadata)
      ? (metadata as Record<string, unknown>).throughGeneration : undefined
    if (typeof through === 'number' && Number.isSafeInteger(through) && through >= 0) {
      // Delayed completion of an older one-shot action cannot invalidate a
      // newer grant or approval. Untagged/malformed lifecycle events always
      // clear access. Native approval independently checks its own generation.
      if (lease && lease.generation > through) return
      if (pendingUnlock?.previousGeneration !== null && pendingUnlock?.previousGeneration !== undefined
        && through <= pendingUnlock.previousGeneration) return
    }
    clear()
  }
  const revoke = async () => { invalidate(); await dispatch('lock').catch(() => undefined) }
  function current(e: number, key: string) { return epoch === e && boundary() === key && (!lease || until > clock()) }
  async function access<T>(name: string, request: Record<string, unknown>, parse: (value: unknown) => T): Promise<T> {
    const e = epoch, key = bound, grant = lease
    if (!grant || !current(e, key)) { void revoke(); throw stale() }
    const revisionAtStart = sourceRevision
    let value: unknown
    try { value = await dispatch(name, { ...request, lease: grant }) }
    catch { if (epoch === e) void revoke(); throw stale() }
    if (!current(e, key) || lease !== grant) { throw stale() }
    if (sourceWrites.has(name)) { sourceRevision++; signal() }
    if ((['context_preview', 'local_inference', 'transcript', 'conversations'].includes(name)) && revisionAtStart !== sourceRevision) throw stale()
    try { return parse(value) } catch { void revoke(); throw stale() }
  }
  async function runSnapshot(name: 'snapshot_create' | 'snapshot_restore', id?: string): Promise<SnapshotCompletion> {
    const e = epoch, key = bound, grant = lease, expiresAt = until
    if (!grant || !current(e, key)) { void revoke(); throw stale() }
    if (id !== undefined) snapshotId(id)
    const action = {}; snapshotAction = action
    clear()
    try {
      const value = obj(await dispatch(name, { lease: grant, ...(id !== undefined ? { id } : {}) }))
      if (snapshotAction !== action || boundary() !== key || clock() >= expiresAt) throw stale()
      const resultId = snapshotId(value.id)
      if (value.locked !== true || (id !== undefined && resultId !== id)
        || Object.keys(value).some(field => field !== 'id' && field !== 'locked')) throw stale()
      snapshotAction = null
      return { id: resultId, locked: true }
    } catch {
      if (snapshotAction === action) {
        snapshotAction = null
        // Also closes the native grant if request parsing failed before the
        // native one-shot action began. Never revoke a newer local session.
        void dispatch('lock').catch(() => undefined)
      }
      throw stale()
    }
  }
  async function changeProject(op: 'create' | 'switch' | 'delete', id?: string): Promise<void> {
    const e = epoch, key = bound, grant = lease, expiresAt = until
    if (!grant || !current(e, key)) { void revoke(); throw stale() }
    if (op !== 'create') uuid(id)
    else if (id !== undefined) throw stale()
    const action = {}; snapshotAction = action; clear()
    try {
      const result = await dispatch('project_change', { lease: grant, op, ...(id !== undefined ? { id } : {}) })
      if (snapshotAction !== action || boundary() !== key || clock() >= expiresAt || result !== null) throw stale()
      snapshotAction = null
    } catch {
      if (snapshotAction === action) { snapshotAction = null; void dispatch('lock').catch(() => undefined) }
      throw stale()
    }
  }
  return {
    subscribe(fn: () => void) { changed.add(fn); return () => { changed.delete(fn) } },
    session(): BrainSession { return { unlocked: !!lease && until > clock(), scope: activeScope, remainingMs: Math.max(0, until - clock()) } },
    invalidate,
    lock: revoke,
    async check(): Promise<BrainStatus> {
      const e = epoch, key = boundary(), grant = lease
      try {
        const result = status(await dispatch('status'))
        if (e !== epoch || key !== boundary()) throw stale()
        if (lease && (result.locked || result.generation !== lease.generation || !result.available)) invalidate()
        return result
      } catch (error) {
        // A failed current check must close its grant. A superseded check is
        // only a stale observation: it cannot cancel a later unlock or the
        // one-shot snapshot action that already cleared renderer access.
        if (e === epoch && grant && lease === grant) void revoke()
        throw error
      }
    },
    async unlock(): Promise<BrainSession> {
      invalidate()
      const e = epoch, key = boundary()
      const approval = { previousGeneration: lastGeneration }; pendingUnlock = approval
      try {
        // Register native invalidation before opening approval. A revoke during
        // the dialog invalidates the pending response as well as an active grant.
        if (!stopEvents && transport.listenInvalidated) {
          const off = await transport.listenInvalidated(nativeInvalidated)
          if (e !== epoch || key !== boundary()) { off(); throw stale() }
          stopEvents = off
        }
        const raw = obj(await dispatch('unlock')), rawLease = obj(raw.lease)
        const result: Unlock = { lease: { token: str(rawLease.token, 256), generation: num(rawLease.generation) },
          scope: scope(raw.scope), expiresInMs: num(raw.expiresInMs) }
        if (e !== epoch || key !== boundary() || !result.lease.token || result.expiresInMs <= 0 || result.expiresInMs > 900_000) {
          void revoke(); throw stale()
        }
        lease = result.lease; bound = key; activeScope = result.scope; until = clock() + result.expiresInMs
        lastGeneration = Math.max(lastGeneration ?? 0, result.lease.generation)
        timer = setTimeout(() => { void revoke() }, result.expiresInMs)
        signal(); return this.session()
      } finally { if (pendingUnlock === approval) pendingUnlock = null }
    },
    list: () => access('list', {}, value => {
      if (!Array.isArray(value) || value.length > 100) throw stale()
      return value.map(memory)
    }),
    get: (id: string) => access('get', { id }, memory),
    create: (title: string, content: string, source?: QuoteSource) => access('create', { title, content, ...(source ? { source } : {}) }, memory),
    review: (id: string, revision: number) => access('review', { id, revision }, memory),
    update: (id: string, revision: number, title: string, content: string) => access('update', { id, revision, title, content }, memory),
    forget: (id: string, revision: number) => access('delete', { id, revision }, () => undefined),
    search: (query: string) => access('search', { query }, value => {
      if (!Array.isArray(value) || value.length > 100) throw stale()
      return value.map(memory)
    }),
    snapshots: () => access('snapshots', {}, value => {
      if (!Array.isArray(value) || value.length > 100) throw stale()
      const rows = value.map(snapshot)
      if (new Set(rows.map(row => row.id)).size !== rows.length) throw stale()
      return rows
    }),
    createSnapshot: () => runSnapshot('snapshot_create'),
    restoreSnapshot: (id: string) => runSnapshot('snapshot_restore', id),
    projects: () => access('projects', {}, value => {
      const ids = array(value, 64, uuid)
      if (new Set(ids).size !== ids.length) throw stale()
      return ids
    }),
    changeProject,
    maintenance: () => access('maintenance', {}, value => {
      const v = obj(value)
      return { memories: num(v.memories), documents: num(v.documents), chunks: num(v.chunks) } as NativeMaintenance
    }),
    documents: () => access('documents', {}, value => array(obj(value).documents, 64, document)),
    document: (id: string, revision: number) => access('document', { id: digest(id), revision: num(revision) }, value => {
      const v = obj(value)
      const candidates = array(v.candidates, 128, value => {
        const r = array(value, 8, value => str(value))
        if (r.length !== 8 || !['pending', 'reviewed'].includes(r[4])) throw stale()
        return { id: digest(r[0]), node: digest(r[1]), label: str(r[2], 360), kind: str(r[3], 64), state: r[4],
          revision: storedNumber(r[5]), start: storedNumber(r[6]), end: storedNumber(r[7]) }
      })
      return { id: digest(v.id), name: str(v.name), revision: storedNumber(v.revision), chunks: array(v.chunks, 128, citation), candidates } as DocumentDetail
    }),
    selectDocument: () => access('document_select', {}, value => {
      const v = obj(value), bytes = num(v.bytes), expiresInMs = num(v.expires_in_ms)
      if (bytes > 128 * 1024 || expiresInMs > 120_000 || expiresInMs === 0 || !['text/plain', 'text/markdown', 'text/x-rust'].includes(String(v.mime))) throw stale()
      return { selectionId: uuid(v.selection_id), name: str(v.name), mime: str(v.mime), bytes, digest: digest(v.digest), expiresInMs } as NativeSelection
    }),
    importDocument: (selectionId: string, revision: number) => access('document_import', { selection_id: uuid(selectionId), revision: num(revision) }, digest),
    changeDocument: (id: string, revision: number, action: 'delete' | 'archive' | 'reindex') => access('document_change',
      { id: digest(id), revision: num(revision), action }, value => { if (value !== null) throw stale() }),
    contextPreview: (query: string) => access('context_preview', { query: str(query, 256) }, parseContext),
    conversations: () => access('conversations', {}, value => array(value, 128, raw => {
      if (!Array.isArray(raw) || raw.length !== 3) throw stale()
      return { id: uuid(raw[0]), count: storedNumber(raw[1]), stamp: storedNumber(raw[2]) }
    })),
    transcript: (id: string) => access('transcript', { id: uuid(id) }, value => array(value, 64, raw => {
      const v = obj(raw)
      return { id: uuid(v.id), sequence: num(v.sequence), question: str(v.question, 2048), answer: str(v.answer, 8192), sources: parseContext(v.sources) }
    })),
    forgetConversation: (id: string) => access('forget_conversation', { id: uuid(id) }, value => { if (value !== null) throw stale() }),
    suggestTurn: (id: string) => access('suggest_turn', { id: uuid(id) }, uuid),
    localInference: (query: string, question: string, model: string, thread?: {conversation:string; parent:string}, consolidate = false) => access('local_inference',
      { query: str(query, 256), question: str(question, 2048), model, ...(thread ? {conversation:uuid(thread.conversation), parent:uuid(thread.parent)} : {}), ...(consolidate ? {consolidate:true} : {}) }, value => {
        const v = obj(value)
        return { answer: str(v.answer, 8192), sources: parseContext(v.sources), conversation: uuid(v.conversation), turn: uuid(v.turn) }
      }),
    searchDocuments: (query: string) => access('document_search', { query: str(query, 256) }, value => array(value, 12, citation)),
    searchGraph: (query: string) => access('graph_search', { query: str(query, 256) }, value => array(value, 64, graphRow)),
    graphNode: (id: string) => access('graph_node', { id: digest(id) }, value => {
      const v = obj(value)
      return { ...graphSummary(v), sources: array(v.sources, 8, boundedEvidence), edges: array(v.edges, 64, edgeRow), verification: str(v.verification, 64) } as GraphNode
    }),
    walkGraph: (id: string) => access('graph_walk', { id: digest(id) }, value => {
      const v = obj(value)
      return { nodes: array(v.nodes, 64, graphSummary), edges: array(v.edges, 128, value => {
        const e = obj(value)
        return { id: digest(e.id), src: digest(e.src), dst: digest(e.dst), kind: str(e.relation, 64), state: 'reviewed', revision: storedNumber(e.revision) }
      }) } as GraphWalk
    }),
    changeGraph: (action: NativeGraphAction) => access('graph_change', { action: {
      op: action.op, id: digest(action.id), revision: num(action.revision), ...('accept' in action ? { accept: flag(action.accept) } : {}),
    } }, digest),
    source: (id: string) => access('source', { id }, value => {
      const v = obj(value)
      if (!Array.isArray(v.evidence) || v.evidence.length > 128) throw stale()
      const result: MemorySource = { id: str(v.id, 120), revision: num(v.revision), evidence: v.evidence.map(value => {
        const row = obj(value)
        return { actor: str(row.actor, 256), evidence: str(row.evidence, 4096), revision: num(row.revision), at: num(row.at) }
      }) }
      if (v.chatSource !== undefined && v.chatSource !== null) {
        const q = obj(v.chatSource)
        if (q.trust !== 'user-supplied') throw stale()
        result.chatSource = { conversationId: str(q.conversationId, 120), messageId: str(q.messageId, 120), revision: num(q.revision), digest: str(q.digest, 64), trust: q.trust }
      }
      return result
    }),
    dispose() { const hadAccess = !!lease || !!snapshotAction; invalidate(); stopEvents?.(); stopEvents = undefined; changed.clear(); if (hadAccess) void dispatch('lock').catch(() => undefined) },
  }
}
export type SecondBrainClient = ReturnType<typeof createSecondBrainClient>
