import { backendCall } from '../../api/backend'
import { safeMemoryFields } from '../../lib/memory-ingestion'
import { bindDocumentSource, currentDocumentSource, documentSourceDeleted, forgetDocumentSource, documentRoomIdentity, watchDocumentRoom } from '../../lib/memory-policy-session'
import { setChunkKeeper, useRAGStore } from '../../stores/ragStore'
import type { DocumentMeta, TextChunk } from '../../types/rag'
import { decisionVaultAvailable } from '../policy/decision-vault'

interface DocumentCopy { meta: DocumentMeta; chunks: TextChunk[] }
interface Journal { version: 1; scope: string; docs: DocumentCopy[]; deleted: string[] }
const limit = 8 * 1024 * 1024
const idOK = (v: unknown): v is string => typeof v === 'string' && /^[a-zA-Z0-9-][a-zA-Z0-9_-]{0,159}$/.test(v) && safeMemoryFields([v])
const numberOK = (v: unknown) => typeof v === 'number' && Number.isSafeInteger(v) && v >= 0
function fields(value: unknown, keys: string[]): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value) && Object.keys(value).every(k => keys.includes(k))
}
function validCopy(copy: unknown): copy is DocumentCopy {
  if (!fields(copy, ['meta', 'chunks']) || !fields(copy.meta, ['id','name','type','size','addedAt','chunkCount','contentHash'])) return false
  const m = copy.meta
  if (!idOK(m.id) || typeof m.name !== 'string' || !safeMemoryFields([m.name]) || !['pdf','docx','txt'].includes(String(m.type)) ||
      !numberOK(m.size) || !numberOK(m.addedAt) || (m.contentHash !== undefined && !/^[a-f0-9]{64}$/i.test(String(m.contentHash)))) return false
  const chunks = copy.chunks
  return Array.isArray(chunks) && chunks.length > 0 && chunks.length === m.chunkCount && chunks.length <= 8192 &&
    new Set(chunks.map(c => c?.id)).size === chunks.length && new Set(chunks.map(c => c?.index)).size === chunks.length && chunks.every(c =>
      fields(c, ['id','documentId','content','embedding','index']) && idOK(c.id) && c.documentId === m.id &&
      numberOK(c.index) && Number(c.index) < chunks.length && typeof c.content === 'string' && safeMemoryFields([c.content]) &&
      Array.isArray(c.embedding) && c.embedding.length <= 8192 && c.embedding.every(Number.isFinite))
}
function parse(raw: string | null, scope: string): Journal {
  if (raw === null) return { version: 1, scope, docs: [], deleted: [] }
  if (typeof raw !== 'string' || raw.length > limit) throw new Error('Invalid journal size')
  const j = JSON.parse(raw)
  if (!fields(j, ['version','scope','docs','deleted']) || j.version !== 1 || j.scope !== scope ||
    !Array.isArray(j.deleted) || !j.deleted.every(idOK) || !Array.isArray(j.docs) || !j.docs.every(validCopy)) throw new Error('Invalid journal')
  const deleted = new Set(j.deleted)
  if (new Set(j.docs.map(d => d.meta.id)).size !== j.docs.length || j.docs.some(d => deleted.has(d.meta.id))) throw new Error('Conflicting journal')
  return { version: 1, scope, docs: j.docs, deleted: j.deleted }
}
let queue: Promise<unknown> = Promise.resolve()
function serial<T>(work: () => Promise<T>): Promise<T> {
  const next = queue.then(work, work)
  queue = next.catch(() => undefined)
  return next
}
let epoch = 0
let installed: (() => void) | null = null
function lease() {
  const room = documentRoomIdentity()
  const start = epoch
  if (!room) return null
  return { ...room, current: () => {
    const now = documentRoomIdentity()
    return start === epoch && room.key === now?.key && room.epoch === now.epoch
  } }
}
type Lease = NonNullable<ReturnType<typeof lease>>
// Only the native host can bind a journal. The room key and observed epoch
// identify the requested partition and cannot establish caller authority.
async function load(l: Lease) {
  if (!l.current()) throw new Error('Room changed')
  const raw = await backendCall<string | null>('read_document_journal', { scope: l.key, generation: l.epoch })
  if (!l.current()) throw new Error('Room changed')
  return { raw, journal: parse(raw, l.key) }
}
async function replace(l: Lease, expected: string | null, j: Journal) {
  const data = JSON.stringify(j)
  if (!l.current() || data.length > limit) return false
  await backendCall('replace_document_journal', { scope: l.key, generation: l.epoch, expected, data })
  return l.current()
}
export function keepDocumentNatively(id: string, chunks: TextChunk[]): Promise<boolean> {
  const l = lease()
  const meta = l && useRAGStore.getState().documents[l.id]?.find(d => d.id === id)
  const copy = { meta, chunks }
  if (!l || !currentDocumentSource(id, l.key) || !validCopy(copy)) return Promise.resolve(false)
  return serial(async () => {
    const {raw, journal} = await load(l)
    if (journal.deleted.includes(id) || !useRAGStore.getState().documents[l.id]?.includes(meta!)) return false
    journal.docs = [...journal.docs.filter(d => d.meta.id !== id), copy]
    return replace(l, raw, journal)
  }).catch(() => false)
}
export function mergeDocumentJournal(): Promise<number> {
  const l = lease()
  if (!l) return Promise.resolve(0)
  return serial(async () => {
    const { raw, journal } = await load(l)
    const pendingDeletes = journal.docs.filter(d => documentSourceDeleted(d.meta.id,l.key)).map(d => d.meta.id)
    if (pendingDeletes.length) {
      journal.docs = journal.docs.filter(d => !pendingDeletes.includes(d.meta.id))
      journal.deleted.push(...pendingDeletes)
      if (!(await replace(l,raw,journal))) return 0
    }
    if (!l.current()) return 0
    const state = useRAGStore.getState()
    const docs = state.documents[l.id] ?? []
    const otherIds = new Set(Object.entries(state.documents).filter(([room]) => room !== l.id).flatMap(([,ds]) => ds.map(d => d.id)))
    if (journal.docs.some(d => otherIds.has(d.meta.id) || !bindDocumentSource(d.meta.id,l.key))) return 0
    const missing = journal.docs.filter(d => !docs.some(m => m.id === d.meta.id))
    const ids = new Set([...journal.deleted, ...journal.docs.map(d => d.meta.id)])
    useRAGStore.setState({ documents: { ...state.documents, [l.id]: [...docs.filter(m => !journal.deleted.includes(m.id)), ...missing.map(d => d.meta)] },
      chunks: [...state.chunks.filter(c => !ids.has(c.documentId)), ...journal.docs.flatMap(d => d.chunks)] })
    return missing.length
  }).catch(() => 0)
}
export async function pruneDocumentJournal(): Promise<void> { await queue }
export function installDocumentJournal(): () => void {
  if (installed) return installed
  if (!decisionVaultAvailable()) return () => {}
  let identity = JSON.stringify(documentRoomIdentity())
  const stop = watchDocumentRoom(() => {
    const next = JSON.stringify(documentRoomIdentity())
    if (identity !== next) { epoch++; identity = next; if (next !== 'null') void mergeDocumentJournal() }
  })
  setChunkKeeper(keepDocumentNatively, () => lease()?.current ?? (() => false), true)
  const unsubscribe = useRAGStore.subscribe((state, prev) => {
    if (prev.documents === state.documents) return
    const l = lease()
    if (!l) return
    const removed = (prev.documents[l.id] ?? []).filter(m => !(state.documents[l.id] ?? []).some(d => d.id === m.id)).map(m => m.id)
    if (!removed.length) return
    for (const id of removed) forgetDocumentSource(id,l.key)
    void serial(async () => {
      const {raw, journal} = await load(l)
      const ids = removed.filter(id => journal.docs.some(d => d.meta.id === id))
      if (!ids.length) return
      journal.docs = journal.docs.filter(d => !ids.includes(d.meta.id))
      journal.deleted = Array.from(new Set([...journal.deleted, ...ids]))
      await replace(l, raw, journal)
    }).catch(() => undefined)
  })
  installed = () => { epoch++; stop(); unsubscribe(); setChunkKeeper(null); installed = null }
  return installed
}
export function __resetDocumentJournalForTests(): void { installed?.(); queue = Promise.resolve() }
