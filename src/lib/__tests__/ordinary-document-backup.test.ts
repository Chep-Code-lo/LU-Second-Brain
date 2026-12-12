// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
const disk = vi.hoisted(() => ({ chunks: {} as Record<string, import('../../types/rag').TextChunk[]>, revision: 0 }))
vi.mock('../../api/backend', () => ({ backendCall: vi.fn(), isTauri: () => true }))
vi.mock('../ragDB', () => ({
  exportAllChunks: vi.fn(async () => disk.chunks), ragChunksRevision: () => disk.revision,
  onChunksSaved: () => () => {},
  importAllChunks: vi.fn(async (chunks: typeof disk.chunks, current: () => boolean) => { disk.revision++; if (!current()) throw new Error('revoked'); Object.assign(disk.chunks, chunks); return Object.keys(chunks).length }),
}))
import { backendCall } from '../../api/backend'
import { exportAllChunks, importAllChunks } from '../ragDB'
import { useChatStore } from '../../stores/chatStore'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { useMemoryStore } from '../../stores/memoryStore'
import { useSettingsStore } from '../../stores/settingsStore'
import { useRAGStore } from '../../stores/ragStore'
import { bindDocumentSource, currentDocumentSource, documentRoomIdentity, forgetDocumentSource, useMemoryBindings } from '../memory-policy-session'
import { backupRagChunksIfChanged, restoreOrdinaryDocumentBackup, parseOrdinaryDocumentBackup, __resetRagBackupForTests, installOrdinaryDocumentBackup, type OrdinaryDocumentBackup } from '../rag-backup'
import type { DocumentMeta, TextChunk } from '../../types/rag'

const call = vi.mocked(backendCall)
const meta: DocumentMeta = { id: 'doc-a', name: 'ordinary.txt', type: 'txt', size: 20, addedAt: 1, chunkCount: 1 }
const chunk: TextChunk = { id: 'chunk-a', documentId: meta.id, content: 'Ordinary synthetic text', embedding: [0.1, 0.2], index: 0 }
let roomId: string
let scope: string
let archived: string | null
let stop: (() => void) | undefined
const envelope = (): OrdinaryDocumentBackup => ({ version: 1, kind: 'ordinary-documents', scope, docs: [{ meta, chunks: [chunk] }], deleted: [] })
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(done => { resolve = done }); return { resolve, promise } }
beforeEach(() => {
  localStorage.clear()
  __resetRagBackupForTests()
  useCloudAuthStore.getState().setSignedOut()
  useMemoryStore.setState({ activeMemoryOwner: null })
  useMemoryBindings.setState({ rooms: {} })
  useSettingsStore.setState({ personas: [], activePersonaId: undefined })
  useChatStore.setState({ conversations: [], activeConversationId: null })
  roomId = useChatStore.getState().createConversation('fixture', '')
  scope = documentRoomIdentity()!.key
  expect(bindDocumentSource(meta.id, scope)).toBe(true)
  useRAGStore.setState({ documents: { [roomId]: [meta] }, pausedIndex: {}, chunks: [] })
  disk.chunks = { [meta.id]: [chunk] }; disk.revision = 0; archived = null
  call.mockReset().mockImplementation(async command => {
    if (command === 'restore_rag_chunks') return archived
    return undefined
  })
  vi.mocked(exportAllChunks).mockClear()
  vi.mocked(importAllChunks).mockClear()
})
afterEach(() => { stop?.(); stop = undefined; vi.restoreAllMocks() })

it('backs up only the current verified ordinary pool and never exports memory vectors', async () => {
  disk.chunks.foreign = [{ ...chunk, id: 'foreign-chunk', documentId: 'foreign' }]
  expect(await backupRagChunksIfChanged()).toBe('written')
  const data = call.mock.calls.find(([name]) => name === 'backup_rag_chunks')?.[1]?.data as string
  expect(parseOrdinaryDocumentBackup(data, scope)).toEqual(envelope())
  expect(data).not.toMatch(/foreign|__memory_vectors__|managedLocal/)
  expect(await backupRagChunksIfChanged()).toBe('unchanged')
  expect(exportAllChunks).toHaveBeenCalledTimes(1)
})

it('restores missing list metadata and passages only with the retained exact source binding', async () => {
  archived = JSON.stringify(envelope()); disk.chunks = {}
  useRAGStore.setState({ documents: {} })
  expect(await restoreOrdinaryDocumentBackup()).toBe(1)
  expect(useRAGStore.getState().documents[roomId]).toEqual([meta])
  expect(disk.chunks[meta.id]).toEqual([chunk])
  expect(currentDocumentSource(meta.id, scope)).toBe(true)
})

it('checks a retained archive once after restart and writes again only for changed documents', async () => {
  archived = JSON.stringify(envelope())
  expect(await backupRagChunksIfChanged()).toBe('unchanged')
  expect(call.mock.calls.some(([name]) => name === 'backup_rag_chunks')).toBe(false)
  const second = { ...meta, id: 'doc-b', name: 'second.txt' }
  expect(bindDocumentSource(second.id, scope)).toBe(true)
  disk.chunks[second.id] = [{ ...chunk, id: 'chunk-b', documentId: second.id }]
  disk.revision++
  useRAGStore.setState({ documents: { [roomId]: [meta, second] } })
  expect(await backupRagChunksIfChanged()).toBe('written')
  expect(call.mock.calls.filter(([name]) => name === 'backup_rag_chunks')).toHaveLength(1)
})

it('retries a failed native write on the next beat', async () => {
  let refused = false
  call.mockImplementation(async command => {
    if (command === 'restore_rag_chunks') return null
    if (!refused) { refused = true; throw new Error('Synthetic disk refusal') }
    return undefined
  })
  expect(await backupRagChunksIfChanged()).toBe('failed')
  expect(await backupRagChunksIfChanged()).toBe('written')
  expect(call.mock.calls.filter(([name]) => name === 'backup_rag_chunks')).toHaveLength(2)
})

it('does not publish recovered metadata when successful chunk requests later abort before commit', async () => {
  archived = JSON.stringify(envelope()); disk.chunks = {}
  useRAGStore.setState({ documents: {} })
  vi.mocked(importAllChunks).mockRejectedValueOnce(new Error('Document restore transaction aborted'))
  expect(await restoreOrdinaryDocumentBackup()).toBe(0)
  expect(useRAGStore.getState().documents[roomId]).toBeUndefined()
})

it('keeps newer existing passages during recovery', async () => {
  archived = JSON.stringify(envelope())
  disk.chunks = { [meta.id]: [{ ...chunk, content: 'Newer text' }] }
  await restoreOrdinaryDocumentBackup()
  expect(disk.chunks[meta.id][0].content).toBe('Newer text')
  expect(importAllChunks).not.toHaveBeenCalled()
})

it.each(['passages', 'document list'] as const)('retains newer %s written while recovery reads IndexedDB', async kind => {
  archived = JSON.stringify(envelope()); disk.chunks = {}
  const waiting = deferred<typeof disk.chunks>()
  vi.mocked(exportAllChunks).mockReturnValueOnce(waiting.promise)
  const pending = restoreOrdinaryDocumentBackup()
  await vi.waitFor(() => expect(exportAllChunks).toHaveBeenCalled())
  if (kind === 'passages') disk.revision++
  if (kind === 'document list') useRAGStore.setState(s => ({ documents: { ...s.documents, newer: [] } }))
  waiting.resolve({})
  expect(await pending).toBe(0)
  expect(importAllChunks).not.toHaveBeenCalled()
})

it('preserves an archive after sidecar loss and shows the document as not fully saved without inventing provenance', async () => {
  archived = JSON.stringify(envelope()); disk.chunks = {}
  localStorage.removeItem('lu-document-origin-v1/' + meta.id)
  useRAGStore.setState({ documents: {} })
  expect(await restoreOrdinaryDocumentBackup()).toBe(0)
  expect(importAllChunks).not.toHaveBeenCalled()
  expect(currentDocumentSource(meta.id, scope)).toBe(false)
  expect(useRAGStore.getState().pausedIndex[roomId]).toMatchObject([{ code: 'not_saved', name: meta.name }])
  expect(await backupRagChunksIfChanged()).toBe('failed')
  expect(call.mock.calls.some(([name]) => name === 'backup_rag_chunks')).toBe(false)
  expect(archived).toBe(JSON.stringify(envelope()))
})

it('marks an already listed document for re-selection after source-sidecar and passage loss', async () => {
  archived = JSON.stringify(envelope()); disk.chunks = {}
  const retained = archived
  localStorage.removeItem('lu-document-origin-v1/' + meta.id)
  expect(useRAGStore.getState().documents[roomId]).toEqual([meta])
  expect(await restoreOrdinaryDocumentBackup()).toBe(0)
  expect(importAllChunks).not.toHaveBeenCalled()
  expect(currentDocumentSource(meta.id, scope)).toBe(false)
  expect(useRAGStore.getState().documents[roomId]).toEqual([])
  expect(useRAGStore.getState().pausedIndex[roomId]).toMatchObject([{ code: 'not_saved', name: meta.name }])
  expect(archived).toBe(retained)
  expect(call.mock.calls.some(([name]) => name === 'backup_rag_chunks')).toBe(false)
})

it('retains unknown archived bytes while backing up a newly selected verified source', async () => {
  archived = JSON.stringify(envelope()); const retained = archived
  localStorage.removeItem('lu-document-origin-v1/' + meta.id)
  const newer = { ...meta, id: 'doc-reselected', name: 'newly-selected.txt' }
  const newerChunks = [{ ...chunk, id: 'chunk-reselected', documentId: newer.id, content: 'New verified ordinary source' }]
  expect(bindDocumentSource(newer.id, scope)).toBe(true)
  useRAGStore.setState({ documents: { [roomId]: [newer] } })
  disk.chunks = { [newer.id]: newerChunks }; disk.revision++
  expect(await backupRagChunksIfChanged()).toBe('written')
  const data = call.mock.calls.find(([name]) => name === 'backup_rag_chunks')?.[1]?.data as string
  const saved = parseOrdinaryDocumentBackup(data, scope)
  expect(JSON.stringify(saved.docs.find(copy => copy.meta.id === meta.id))).toBe(JSON.stringify(JSON.parse(retained).docs[0]))
  expect(saved.docs.find(copy => copy.meta.id === newer.id)).toEqual({ meta: newer, chunks: newerChunks })
  expect(currentDocumentSource(meta.id, scope)).toBe(false)
  archived = data
  await restoreOrdinaryDocumentBackup()
  expect(importAllChunks).not.toHaveBeenCalled()
  expect(useRAGStore.getState().documents[roomId]).toEqual([newer])
  expect(currentDocumentSource(meta.id, scope)).toBe(false)
})

it('rejects a delayed verified append after its source is revoked while retaining the unknown copy', async () => {
  archived = JSON.stringify(envelope()); const retained = archived
  localStorage.removeItem('lu-document-origin-v1/' + meta.id)
  const newer = { ...meta, id: 'doc-reselected' }
  expect(bindDocumentSource(newer.id, scope)).toBe(true)
  useRAGStore.setState({ documents: { [roomId]: [newer] } })
  disk.chunks = { [newer.id]: [{ ...chunk, id: 'chunk-reselected', documentId: newer.id }] }; disk.revision++
  const waiting = deferred<string | null>()
  call.mockImplementation(async command => command === 'restore_rag_chunks' ? waiting.promise : undefined)
  const work = backupRagChunksIfChanged()
  await vi.waitFor(() => expect(call).toHaveBeenCalledWith('restore_rag_chunks', { scope }))
  expect(forgetDocumentSource(newer.id, scope)).toBe(true)
  waiting.resolve(archived)
  expect(await work).toBe('failed')
  expect(call.mock.calls.some(([name]) => name === 'backup_rag_chunks')).toBe(false)
  expect(archived).toBe(retained)
  expect(currentDocumentSource(meta.id, scope)).toBe(false)
})

it('does not resurrect an explicitly deleted source and persists its tombstone', async () => {
  archived = JSON.stringify(envelope())
  expect(forgetDocumentSource(meta.id, scope)).toBe(true)
  useRAGStore.setState({ documents: {} })
  expect(await restoreOrdinaryDocumentBackup()).toBe(0)
  expect(useRAGStore.getState().pausedIndex[roomId]).toBeUndefined()
  expect(await backupRagChunksIfChanged()).toBe('written')
  const data = call.mock.calls.find(([name]) => name === 'backup_rag_chunks')?.[1]?.data as string
  expect(parseOrdinaryDocumentBackup(data, scope)).toMatchObject({ docs: [], deleted: [meta.id] })
})

it.each(['account', 'conversation', 'source'] as const)('omits a delayed backup after %s invalidation', async kind => {
  const waiting = deferred<typeof disk.chunks>()
  vi.mocked(exportAllChunks).mockReturnValueOnce(waiting.promise)
  const work = backupRagChunksIfChanged()
  if (kind === 'account') { useCloudAuthStore.setState({ status: 'probing' }); useCloudAuthStore.getState().setSignedOut() }
  if (kind === 'conversation') useChatStore.getState().createConversation('fixture', '')
  if (kind === 'source') forgetDocumentSource(meta.id, scope)
  waiting.resolve(disk.chunks)
  expect(await work).toBe('failed')
  expect(call.mock.calls.some(([name]) => name === 'backup_rag_chunks')).toBe(false)
})

it.each(['account', 'conversation'] as const)('does not import a late archive after an %s switch and return', async kind => {
  const waiting = deferred<string | null>()
  call.mockImplementation(async command => command === 'restore_rag_chunks' ? waiting.promise : undefined)
  const work = restoreOrdinaryDocumentBackup()
  if (kind === 'account') { useCloudAuthStore.setState({ status: 'probing' }); useCloudAuthStore.getState().setSignedOut() }
  if (kind === 'conversation') { useChatStore.getState().createConversation('fixture', ''); useChatStore.getState().setActiveConversation(roomId) }
  waiting.resolve(JSON.stringify(envelope()))
  expect(await work).toBe(0)
  expect(importAllChunks).not.toHaveBeenCalled()
})

it.each(['memory', 'foreign scope', 'foreign chunk', 'unknown fields', 'duplicate chunk', 'secret'] as const)('rejects %s in the archived format', async kind => {
  const value: Record<string, unknown> = JSON.parse(JSON.stringify(envelope()))
  if (kind === 'memory') value.__memory_vectors__ = {}
  if (kind === 'foreign scope') value.scope = 'foreign'
  const copy = (value.docs as OrdinaryDocumentBackup['docs'])[0]
  if (kind === 'foreign chunk') copy.chunks[0].documentId = 'foreign'
  if (kind === 'unknown fields') (copy.meta as unknown as Record<string, unknown>).managedLocal = true
  if (kind === 'duplicate chunk') copy.chunks.push(copy.chunks[0])
  if (kind === 'secret') copy.chunks[0].content = 'password=synthetic_secret'
  archived = JSON.stringify(value)
  expect(await restoreOrdinaryDocumentBackup()).toBe(0)
  expect(importAllChunks).not.toHaveBeenCalled()
})

it('a document removed while the lifecycle is installed is marked deleted before the next backup', async () => {
  archived = JSON.stringify(envelope())
  stop = installOrdinaryDocumentBackup()
  await vi.waitFor(() => expect(call).toHaveBeenCalledWith('restore_rag_chunks', { scope }))
  useRAGStore.setState({ documents: {} })
  await vi.waitFor(() => expect(call.mock.calls.some(([name]) => name === 'backup_rag_chunks')).toBe(true))
  const data = call.mock.calls.find(([name]) => name === 'backup_rag_chunks')?.[1]?.data as string
  expect(parseOrdinaryDocumentBackup(data, scope)).toMatchObject({ docs: [], deleted: [meta.id] })
})
