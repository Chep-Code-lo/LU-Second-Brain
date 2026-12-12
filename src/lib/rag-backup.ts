// Ordinary document recovery uses a separate native archive for each current
// room. A source receipt authorizes selection; archived JSON never creates one.
// The old flat collection protocol and its mixed memory vectors stay closed.

import { backendCall } from '../api/backend'
import { exportAllChunks, ragChunksRevision, onChunksSaved } from './ragDB'
import { captureDocumentRoom, currentDocumentSource, documentRoomIdentity, documentSourceDeleted, forgetDocumentSource, watchDocumentRoom } from './memory-policy-session'
import { useRAGStore } from '../stores/ragStore'
import { safeMemoryFields } from './memory-ingestion'
import type { DocumentMeta, TextChunk } from '../types/rag'
import { markDocumentsNotSaved } from './rag-missing-chunks'

/** Reserved key under which the memory vectors ride in the chunk backup.
 *  Never a real documentId. Same value the desktop shell uses. */
export const MEMORY_VECTORS_BACKUP_KEY = '__memory_vectors__'

export const RAG_BACKUP_FINGERPRINT_KEY = 'lu-rag-backup-fingerprint'

export type RagBackupOutcome = 'written' | 'unchanged' | 'failed'

let checkedRevision: string | null = null
let inflight: Promise<RagBackupOutcome> | null = null
export interface OrdinaryDocumentCopy { meta: DocumentMeta; chunks: TextChunk[] }
export interface OrdinaryDocumentBackup { version: 1; kind: 'ordinary-documents'; scope: string; docs: OrdinaryDocumentCopy[]; deleted: string[] }
const backupLimit = 8 * 1024 * 1024
const validId = (value: unknown): value is string => typeof value === 'string' && /^[a-zA-Z0-9-][a-zA-Z0-9_-]{0,159}$/.test(value) && safeMemoryFields([value])
const nonnegative = (value: unknown): value is number => typeof value === 'number' && Number.isSafeInteger(value) && value >= 0
function fields(value: unknown, allowed: string[]): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value) && Object.keys(value).every(key => allowed.includes(key))
}
function validCopy(value: unknown): value is OrdinaryDocumentCopy {
  if (!fields(value, ['meta', 'chunks']) || !fields(value.meta, ['id', 'name', 'type', 'size', 'addedAt', 'chunkCount', 'contentHash'])) return false
  const meta = value.meta
  if (!validId(meta.id) || typeof meta.name !== 'string' || !safeMemoryFields([meta.name]) ||
      !['pdf', 'docx', 'txt'].includes(String(meta.type)) || !nonnegative(meta.size) || !nonnegative(meta.addedAt) ||
      (meta.contentHash !== undefined && (typeof meta.contentHash !== 'string' || !/^[a-f0-9]{64}$/i.test(meta.contentHash)))) return false
  const chunks = value.chunks
  return Array.isArray(chunks) && chunks.length > 0 && chunks.length <= 8192 && chunks.length === meta.chunkCount &&
    new Set(chunks.map(chunk => chunk?.id)).size === chunks.length && new Set(chunks.map(chunk => chunk?.index)).size === chunks.length &&
    chunks.every(chunk => fields(chunk, ['id', 'documentId', 'content', 'embedding', 'index']) && validId(chunk.id) &&
      chunk.documentId === meta.id && nonnegative(chunk.index) && chunk.index < chunks.length && typeof chunk.content === 'string' &&
      safeMemoryFields([chunk.content]) && Array.isArray(chunk.embedding) && chunk.embedding.length <= 8192 && chunk.embedding.every(Number.isFinite))
}
/** Archived bytes never establish a source receipt or a memory grant. */
export function parseOrdinaryDocumentBackup(raw: string, scope: string): OrdinaryDocumentBackup {
  if (typeof raw !== 'string' || raw.length > backupLimit) throw new Error('Invalid document backup size')
  const value: unknown = JSON.parse(raw)
  if (!fields(value, ['version', 'kind', 'scope', 'docs', 'deleted']) || value.version !== 1 || value.kind !== 'ordinary-documents' ||
      value.scope !== scope || !Array.isArray(value.docs) || !value.docs.every(validCopy) ||
      !Array.isArray(value.deleted) || !value.deleted.every(validId)) throw new Error('Invalid ordinary document backup')
  const deleted = new Set(value.deleted)
  if (new Set(value.docs.map(doc => doc.meta.id)).size !== value.docs.length ||
      deleted.size !== value.deleted.length || value.docs.some(doc => deleted.has(doc.meta.id))) throw new Error('Conflicting ordinary document backup')
  return value as unknown as OrdinaryDocumentBackup
}

function sessionRevision(): string {
  const room = documentRoomIdentity()
  return JSON.stringify([ragChunksRevision(), room?.key, room?.epoch, useRAGStore.getState().documents[room?.id ?? '']])
}

/** A short, order independent description of what is in the two stores. Ids
 *  and counts, not the vectors: a document's chunks are written once and never
 *  edited, and a memory vector carries the hash of the text it was made from. */
export function ragBackupFingerprint(
  chunks: Record<string, { id?: string }[]>,
  memory: Record<string, { contentHash?: string | number; dim?: number }>,
): string {
  const docs = Object.keys(chunks).sort().map((id) => `${id}:${chunks[id]?.length ?? 0}`)
  const mem = Object.keys(memory).sort().map((id) => `${id}:${memory[id]?.contentHash ?? ''}:${memory[id]?.dim ?? 0}`)
  return `d${docs.length}[${docs.join(',')}]m${mem.length}[${mem.join(',')}]`
}

export function legacyRagBackupEnabled(): boolean { return false }
const archiveFields = ['version', 'kind', 'scope', 'docs', 'meta', 'id', 'name', 'type', 'size', 'addedAt', 'chunkCount', 'contentHash', 'chunks', 'documentId', 'content', 'embedding', 'index', 'deleted']

async function run(): Promise<RagBackupOutcome> {
  const identity = documentRoomIdentity()
  const room = identity && captureDocumentRoom(identity.id)
  if (!identity || !room) return 'failed'
  const revision = sessionRevision()
  try {
    if (checkedRevision === revision) return 'unchanged'
    const state = useRAGStore.getState()
    const docs = state.documents[identity.id] ?? []
    const chunks = await exportAllChunks()
    if (!room.current() || sessionRevision() !== revision) return 'failed'
    const copies = docs.filter(meta => currentDocumentSource(meta.id, room.key))
      .map(meta => ({ meta, chunks: chunks[meta.id] ?? [] })).filter(validCopy)
    // Unknown/review-required sources stay out; an empty first snapshot must
    // not replace the last good copy after WebView storage was lost.
    const previous = await backendCall<string | null>('restore_rag_chunks', { scope: room.key })
    const saved = previous === null ? null : parseOrdinaryDocumentBackup(previous, room.key)
    if (!room.current() || sessionRevision() !== revision) return 'failed'
    // Unknown prior copies stay untrusted retention bytes. They cannot block
    // newly selected sources from being backed up and never create a receipt.
    const deleted = new Set([...(saved?.deleted ?? []), ...(saved?.docs ?? []).filter(copy => documentSourceDeleted(copy.meta.id, room.key)).map(copy => copy.meta.id)])
    if (!copies.length && deleted.size === 0) return 'failed'
    const copyIds = new Set(copies.map(copy => copy.meta.id))
    const snapshot: OrdinaryDocumentBackup = { version: 1, kind: 'ordinary-documents', scope: room.key,
      docs: [...(saved?.docs ?? []).filter(copy => !copyIds.has(copy.meta.id) && !deleted.has(copy.meta.id)), ...copies.filter(copy => !deleted.has(copy.meta.id))], deleted: [...deleted] }
    const data = JSON.stringify(snapshot)
    parseOrdinaryDocumentBackup(data, room.key)
    if (!room.current() || sessionRevision() !== revision || copies.some(copy => !currentDocumentSource(copy.meta.id, room.key))) return 'failed'
    if (saved && JSON.stringify(saved, archiveFields) === JSON.stringify(snapshot, archiveFields)) {
      checkedRevision = revision
      return 'unchanged'
    }
    await backendCall('backup_rag_chunks', { data })
    if (!room.current() || sessionRevision() !== revision || copies.some(copy => !currentDocumentSource(copy.meta.id, room.key))) return 'failed'
    checkedRevision = revision
    return 'written'
  } catch {
    // Not remembered as checked: the next beat tries again.
    return 'failed'
  } finally { room.close() }
}

/** Restore only a current source pool with an independently retained sidecar.
 * A missing sidecar keeps the native archive intact and visible as a failed
 * reading; importing bytes cannot manufacture its own provenance. */
export async function restoreOrdinaryDocumentBackup(): Promise<number> {
  const identity = documentRoomIdentity()
  const room = identity && captureDocumentRoom(identity.id)
  if (!identity || !room) return 0
  try {
    const raw = await backendCall<string | null>('restore_rag_chunks', { scope: room.key })
    if (!raw || !room.current()) return 0
    const saved = parseOrdinaryDocumentBackup(raw, room.key)
    const documents = useRAGStore.getState().documents
    const chunkRevision = ragChunksRevision()
    const { exportAllChunks: load, importAllChunks } = await import('./ragDB')
    const live = await load()
    if (!room.current() || useRAGStore.getState().documents !== documents || ragChunksRevision() !== chunkRevision) return 0
    const state = useRAGStore.getState()
    const otherIds = new Set(Object.entries(state.documents).filter(([id]) => id !== identity.id).flatMap(([, list]) => list.map(meta => meta.id)))
    const admitted = saved.docs.filter(copy => !otherIds.has(copy.meta.id) && currentDocumentSource(copy.meta.id, room.key))
    const missingBinding = saved.docs.filter(copy => !otherIds.has(copy.meta.id) && !documentSourceDeleted(copy.meta.id, room.key) &&
      !currentDocumentSource(copy.meta.id, room.key))
    const importable = Object.fromEntries(admitted.filter(copy => !live[copy.meta.id]).map(copy => [copy.meta.id, copy.chunks]))
    const imports = Object.keys(importable).length > 0
    const currentPool = () => room.current() && useRAGStore.getState().documents === documents &&
      ragChunksRevision() === chunkRevision + (imports ? 1 : 0) && admitted.every(copy => currentDocumentSource(copy.meta.id, room.key))
    if (imports) await importAllChunks(importable, currentPool, changed => {
      const offRoom = watchDocumentRoom(changed)
      const offDocs = useRAGStore.subscribe(changed)
      return () => { offRoom(); offDocs() }
    })
    if (!currentPool()) return 0
    const current = useRAGStore.getState()
    const currentDocs = current.documents[identity.id] ?? []
    const restored = admitted.filter(copy => currentDocumentSource(copy.meta.id, room.key) && !currentDocs.some(meta => meta.id === copy.meta.id))
    useRAGStore.setState({ documents: { ...current.documents, [identity.id]: [...currentDocs, ...restored.map(copy => copy.meta)] } })
    markDocumentsNotSaved(missingBinding.map(copy => ({ conversationId: identity.id, meta: copy.meta })))
    return restored.length
  } catch { return 0 }
  finally { room.close() }
}

/** Both shells use this lifecycle. Source changes cancel their captured room;
 * no background loop can turn archived JSON into a source receipt. */
export function installOrdinaryDocumentBackup(): () => void {
  let identity = JSON.stringify(documentRoomIdentity())
  let disposed = false
  const recover = () => { if (!disposed) void restoreOrdinaryDocumentBackup() }
  const backup = () => { if (!disposed) void backupRagChunksAfterWrite() }
  const offRoom = watchDocumentRoom(() => {
    const next = JSON.stringify(documentRoomIdentity())
    if (next !== identity) { identity = next; recover() }
  })
  const offDocs = useRAGStore.subscribe((state, previous) => {
    if (state.documents === previous.documents) return
    const room = documentRoomIdentity()
    if (!room) return
    for (const meta of previous.documents[room.id] ?? []) {
      if (!(state.documents[room.id] ?? []).some(doc => doc.id === meta.id)) forgetDocumentSource(meta.id, room.key)
    }
    backup()
  })
  const offChunks = onChunksSaved(backup)
  recover()
  return () => { disposed = true; offRoom(); offDocs(); offChunks() }
}

/**
 * Write the vector backup when the stores differ from the last backup.
 * Never throws. Concurrent calls share one run.
 */
export function backupRagChunksIfChanged(): Promise<RagBackupOutcome> {
  if (inflight) return inflight
  inflight = run().finally(() => { inflight = null })
  return inflight
}

/**
 * The same, but a run that is already going does not count: it may have read
 * the stores before the write that asks for this one. Then one more run
 * follows it. For the write right after a document was read (gap L2).
 */
export function backupRagChunksAfterWrite(): Promise<RagBackupOutcome> {
  const running = inflight
  if (!running) return backupRagChunksIfChanged()
  return running.then(() => backupRagChunksIfChanged())
}

/** Test-only. */
export function __resetRagBackupForTests(): void {
  checkedRevision = null
  inflight = null
}
