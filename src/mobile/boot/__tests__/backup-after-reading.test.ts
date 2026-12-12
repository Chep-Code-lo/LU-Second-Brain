// @vitest-environment jsdom
/**
 * Gap L2, first half (mobile-docs/r38/luecken.md): the passages of a document
 * that was just read go into the native backup at once, not on the next
 * 30 s beat. And the backup loop registers the copy of the saved characters
 * and checks it at the start (gap L3).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { useChatStore } from '../../../stores/chatStore'
import { useCloudAuthStore } from '../../../stores/cloudAuthStore'
import { useMemoryStore } from '../../../stores/memoryStore'
import { useSettingsStore } from '../../../stores/settingsStore'
import { useRAGStore } from '../../../stores/ragStore'
import { bindDocumentSource, currentDocumentSource, documentRoomIdentity, useMemoryBindings } from '../../../lib/memory-policy-session'
import { __resetRagBackupForTests, parseOrdinaryDocumentBackup } from '../../../lib/rag-backup'
import type { DocumentMeta } from '../../../types/rag'

const world = vi.hoisted(() => ({
  chunks: {} as Record<string, unknown[]>,
  revision: 0,
  listeners: new Set<() => void>(),
  ragBackups: [] as string[],
  charactersStarted: 0,
  gate: null as Promise<void> | null,
  nativeGate: null as Promise<void> | null,
  archives: new Map<string, string>(),
}))

vi.mock('../../../api/backend', () => ({
  isTauri: () => true,
  backendCall: async (cmd: string, args: { data?: string; scope?: string } = {}) => {
    if (cmd === 'restore_rag_chunks') return world.archives.get(args.scope ?? '') ?? null
    if (cmd === 'backup_rag_chunks') {
      const data = args.data ?? ''
      world.ragBackups.push(data)
      // Hold the native write after its exact serialized snapshot was taken.
      if (world.nativeGate) await world.nativeGate
      world.archives.set((JSON.parse(data) as { scope: string }).scope, data)
    }
    if (cmd === 'is_onboarding_done') return true
    return null
  },
}))
vi.mock('../../../lib/ragDB', () => ({
  ragChunksRevision: () => world.revision,
  // What the store holds when the read starts; a gate holds the read open.
  exportAllChunks: async () => {
    const snapshot = { ...world.chunks }
    if (world.gate) await world.gate
    return snapshot
  },
  onChunksSaved: (fn: () => void) => {
    world.listeners.add(fn)
    return () => world.listeners.delete(fn)
  },
}))
vi.mock('../../../lib/memoryEmbedDB', () => ({ exportAll: async () => ({}), memoryVectorsRevision: () => 0 }))
vi.mock('../../../lib/store-backup', () => ({ backupStoresIfChanged: async () => {}, flushSyncStoreBackup: () => {}, IDB_STORE_KEYS: new Set<string>() }))
vi.mock('../../../lib/gallery-persist-wiring', () => ({ startGalleryStore: async () => {} }))
vi.mock('../../platform/lifecycle', () => ({ onLifecycle: () => () => {} }))
vi.mock('../restore', () => ({ restoreDecided: Promise.resolve() }))
vi.mock('../../lib/saved-characters-backup', () => ({
  installSavedCharactersBackup: () => true,
  restoreSavedCharactersAtStart: async () => {
    world.charactersStarted++
    return 'skipped'
  },
}))

/** What lib/ragDB saveChunks does: write, then tell the listeners. */
function saveChunks(docId: string): void {
  world.revision++
  world.chunks[docId] = [{ id: `${docId}-0`, documentId: docId, content: `Synthetic ordinary text for ${docId}`, embedding: [0.1, 0.2], index: 0 }]
  for (const fn of world.listeners) fn()
}

const ordinaryRoomId = 'ordinary-phone-room'
function ordinaryRoom(): string {
  useChatStore.setState({ activeConversationId: ordinaryRoomId, conversations: [{
    id: ordinaryRoomId, title: 'Synthetic ordinary room', model: 'fixture', messages: [], systemPrompt: '', createdAt: 1, updatedAt: 1,
  }] })
  const room = documentRoomIdentity()
  expect(room?.id).toBe(ordinaryRoomId)
  expect(useMemoryBindings.getState().rooms).toEqual({})
  return room!.key
}

function selectDocument(id: string, scope: string): DocumentMeta {
  expect(bindDocumentSource(id, scope)).toBe(true)
  const meta: DocumentMeta = { id, name: `${id}.txt`, type: 'txt', size: 32, addedAt: 1, chunkCount: 1 }
  useRAGStore.getState().addDocument(ordinaryRoomId, meta)
  return meta
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 20))

let stop: () => void = () => {}

beforeEach(() => {
  __resetRagBackupForTests()
  localStorage.clear()
  useCloudAuthStore.getState().setSignedOut()
  useMemoryStore.setState({ activeMemoryOwner: null })
  useMemoryBindings.setState({ rooms: {} })
  useSettingsStore.setState(state => ({ personas: [], activePersonaId: undefined, settings: { ...state.settings, onboardingDone: true } }))
  useChatStore.setState({ activeConversationId: null, conversations: [] })
  useRAGStore.setState({ documents: {}, pausedIndex: {}, chunks: [] })
  world.chunks = {}
  world.revision = 0
  world.listeners.clear()
  world.ragBackups = []
  world.charactersStarted = 0
  world.gate = null
  world.nativeGate = null
  world.archives.clear()
})
afterEach(() => { stop(); vi.useRealTimers() })

describe('the backup loop on a phone', () => {
  it('writes the vector backup right after a document was read, well before the 30 s beat', async () => {
    vi.useFakeTimers()
    const startedAt = Date.now()
    const scope = ordinaryRoom()
    const meta = selectDocument('fresh-doc', scope)
    const { startBackup } = await import('../backup')
    stop = startBackup()
    await vi.advanceTimersByTimeAsync(0)
    expect(world.ragBackups).toEqual([])
    expect(world.listeners.size).toBe(2)

    saveChunks(meta.id)
    await vi.advanceTimersByTimeAsync(0)

    expect(world.ragBackups).toHaveLength(1)
    const saved = parseOrdinaryDocumentBackup(world.ragBackups[0], scope)
    expect(saved).toEqual({ version: 1, kind: 'ordinary-documents', scope, docs: [{ meta, chunks: world.chunks[meta.id] }], deleted: [] })
    expect(saved.docs.map(copy => copy.meta.id)).toContain('fresh-doc')
    expect(currentDocumentSource(meta.id, scope)).toBe(true)
    expect(world.archives.get(scope)).toBe(world.ragBackups[0])
    expect(Date.now() - startedAt).toBe(0)
    stop()
    expect(world.listeners.size).toBe(0)
  })

  it('a write while a backup is running still gets its own backup after it', async () => {
    vi.useFakeTimers()
    const startedAt = Date.now()
    const scope = ordinaryRoom()
    const first = selectDocument('first', scope)
    saveChunks(first.id)
    let open: () => void = () => {}
    world.nativeGate = new Promise<void>(resolve => { open = resolve })
    const { startBackup } = await import('../backup')
    stop = startBackup()
    await vi.advanceTimersByTimeAsync(0)
    expect(world.ragBackups).toHaveLength(1)
    expect(world.archives.has(scope)).toBe(false)
    const firstSnapshot = parseOrdinaryDocumentBackup(world.ragBackups[0], scope)
    expect(firstSnapshot.docs.map(copy => copy.meta.id)).toEqual(['first'])

    const during = selectDocument('during', scope)
    saveChunks(during.id)
    await vi.advanceTimersByTimeAsync(0)
    // No second native request can overtake the delayed first write.
    expect(world.ragBackups).toHaveLength(1)
    expect(firstSnapshot.docs.map(copy => copy.meta.id)).not.toContain('during')

    world.nativeGate = null
    open()
    await vi.advanceTimersByTimeAsync(0)

    expect(world.ragBackups).toHaveLength(2)
    const secondSnapshot = parseOrdinaryDocumentBackup(world.ragBackups[1], scope)
    expect(secondSnapshot.scope).toBe(firstSnapshot.scope)
    expect(secondSnapshot.docs.map(copy => copy.meta.id)).toEqual(['first', 'during'])
    expect(secondSnapshot.docs.find(copy => copy.meta.id === during.id)).toEqual({ meta: during, chunks: world.chunks[during.id] })
    expect(currentDocumentSource(during.id, scope)).toBe(true)
    expect(world.archives.get(scope)).toBe(world.ragBackups[1])
    expect(Date.now() - startedAt).toBe(0)
  })

  it('the immediate save notification cannot publish an ownerless collection', async () => {
    const {startBackup} = await import('../backup')
    stop = startBackup()
    await settle()
    saveChunks('during')
    await settle()
    expect(world.ragBackups).toEqual([])
    expect(world.chunks.during).toHaveLength(1)
  })
  it('overlapping collection notifications do not overwrite the scoped journal', async () => {
    const {startBackup} = await import('../backup')
    stop = startBackup()
    saveChunks('first')
    saveChunks('during')
    await settle()
    expect(Object.keys(world.chunks)).toEqual(['first','during'])
    expect(world.ragBackups).toEqual([])
  })
  it('checks the saved characters against their copy once at the start', async () => {
    const { startBackup } = await import('../backup')
    stop = startBackup()
    await settle()
    expect(world.charactersStarted).toBe(1)
  })
})
