// @vitest-environment jsdom
import { act, cleanup, renderHook } from '@testing-library/react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { useChat } from '../useChat'
import { useChatStore } from '../../stores/chatStore'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { useRAGStore } from '../../stores/ragStore'
import { useMemoryStore } from '../../stores/memoryStore'
import { useModelStore } from '../../stores/modelStore'
import { useProviderStore } from '../../stores/providerStore'
import { useSettingsStore } from '../../stores/settingsStore'
import { useGenerationStore } from '../../stores/generationStore'
import { DEFAULT_SETTINGS } from '../../lib/constants'
import { clearTranscriptOrigin, restrictTranscript } from '../../lib/transcript-lineage'
import { setRoomMemoryMode, useMemoryBindings } from '../../lib/memory-policy-session'
import { recallHash } from '../../lib/chat-recall'
import { captureChatRecall } from '../../lib/chat-recall-run'
import { getProviderForModel } from '../../api/providers/registry'
import { OpenAIProvider } from '../../api/providers/openai-provider'
import type { ChatStreamChunk, ProviderConfig, ProviderId } from '../../api/providers/types'
import { getOllamaBase, setOllamaBase } from '../../api/backend'
import { singleModelSlot } from '../../lib/capabilities'
import { recallKey, type RecallVectorRecord } from '../../lib/chatRecallDB'
import type { Conversation } from '../../types/chat'

const env = vi.hoisted(() => ({ running: true, port: 8128, base: 'http://127.0.0.1:8128/v1', single: false }))
vi.mock('../../api/engine', async orig => ({
  ...await orig<typeof import('../../api/engine')>(),
  isManagedBuiltinActive: () => false,
  embedBaseUrl: () => env.base,
  bundledEmbedStatus: async () => ({ running: env.running, healthy: env.running, port: env.port }),
}))
vi.mock('../../lib/capabilities', async orig => ({
  ...await orig<typeof import('../../lib/capabilities')>(), singleModelSlot: () => env.single,
}))
vi.mock('../../api/cloud/supabase', () => ({ getAccessToken: async () => 'synthetic-session-token' }))
vi.mock('../../lib/ttsBridge', () => ({ autoSpeak: vi.fn() }))
vi.mock('../../api/vram-handoff', () => ({ requestGenerationCancel: vi.fn() }))
vi.mock('../useMemory', () => ({ useMemory: () => ({ extractAndSave: vi.fn(async () => {}) }), extractMemoriesFromPair: vi.fn(async () => {}) }))

const MODEL = 'lu-cloud::zai-org/GLM-5.3'
const OLD = 'SYNTHETIC_SEAGULL_RED_SAIL'
const ANSWER = 'SYNTHETIC_RECALL_ANSWER'
const compaction = { id: 'synthetic-compaction', summary: 'We discussed sailing and baking.', upToMessageId: 'cake', replaced: 3, atMessageCount: 4, tokensBefore: 100, tokensAfter: 10, trigger: 'manual' as const, at: 1 }
let embeds: string[][], posts: string[], oldBase: string
let embedEntered: ReturnType<typeof latch>, embedGate: ReturnType<typeof latch> | null
let chatEntered: ReturnType<typeof latch>, chatGate: ReturnType<typeof latch> | null
let firstFailure: boolean
let cacheRecords = new Map<string, RecallVectorRecord>()
let cacheEntered: ReturnType<typeof latch>, cacheGate: ReturnType<typeof latch> | null
let cacheAborts = 0
// A deterministic IndexedDB transaction fixture. Writes enter a private
// transaction and become visible only at oncomplete; abort discards them.
const database = {
  objectStoreNames: { contains: () => true },
  transaction: (_name: string, mode: string) => {
    let aborted = false, finished = false, pending = 0
    const writes = new Map<string, RecallVectorRecord>(), deletions: Array<{ lower: string; upper: string }> = []
    const tx = {
      oncomplete: undefined as (() => void) | undefined, onabort: undefined as (() => void) | undefined, onerror: undefined as (() => void) | undefined, error: null,
      abort: () => { if (aborted || finished) return; aborted = true; cacheAborts++; queueMicrotask(() => tx.onabort?.()) },
      objectStore: (_store: string) => ({
        get: (key: string) => request(() => cacheRecords.get(key)),
        put: (value: RecallVectorRecord, key: string) => request(() => { writes.set(key, value); return key }),
        delete: (range: { lower: string; upper: string }) => request(() => { deletions.push(range) }),
      }),
    }
    function request<T>(run: () => T) {
      pending++
      const r = { result: undefined as T | undefined, onsuccess: undefined as (() => void) | undefined, onerror: undefined as (() => void) | undefined }
      setTimeout(() => { if (aborted) { r.onerror?.(); return }; r.result = run(); r.onsuccess?.(); pending--; if (!pending) void complete() }, 0)
      return r
    }
    async function complete() {
      if (mode === 'readwrite' && writes.size) { cacheEntered.release(); if (cacheGate) await cacheGate.wait }
      if (aborted || finished) return
      for (const range of deletions) for (const key of cacheRecords.keys()) if (key >= range.lower && key < range.upper) cacheRecords.delete(key)
      for (const [key, value] of writes) cacheRecords.set(key, value)
      finished = true; tx.oncomplete?.()
    }
    return tx
  },
}

function latch() { let release!: () => void; const wait = new Promise<void>(r => { release = r }); return { wait, release } }
function response() { return new Response(`data: ${JSON.stringify({ choices: [{ delta: { content: ANSWER }, finish_reason: 'stop' }] })}\n\ndata: [DONE]\n\n`) }
function patch(id: string, values: Partial<Conversation>) {
  useChatStore.setState(s => ({ conversations: s.conversations.map(c => c.id === id ? { ...c, ...values } : c) }))
}
function seed(withCompaction = true) {
  const id = useChatStore.getState().createConversation(MODEL, '')
  for (const [messageId, role, content] of [
    ['boat','user',`My boat has a ${OLD}.`], ['boat-answer','assistant',`Your boat has a ${OLD}.`],
    ['cake','user','Bake a lemon cake.'], ['recent','assistant','Ready for another sailing question.'],
  ] as const) useChatStore.getState().addMessage(id, { id: messageId, role, content, timestamp: 1 })
  if (withCompaction) useChatStore.getState().recordCompaction(id, compaction)
  return id
}
function transition(kind: string, id: string) {
  const c = useChatStore.getState().conversations.find(c => c.id === id)!
  if (kind === 'room') { const other = seed(); useChatStore.setState({ activeConversationId: id }); expect(other).not.toBe(id) }
  else if (kind === 'owner') { const before = useCloudAuthStore.getState(); useCloudAuthStore.setState({ status: 'signed-in', user: { id: 'synthetic-foreign-owner' } }); useCloudAuthStore.setState(before) }
  else if (kind === 'model') { useModelStore.setState({ activeModel: 'openai::foreign' }); useModelStore.setState({ activeModel: MODEL }) }
  else if (kind === 'provider') { const before = useProviderStore.getState().providers; useProviderStore.setState({ providers: { ...before, 'lu-cloud': { ...before['lu-cloud'], baseUrl: 'https://foreign.invalid/v1' } } }); useProviderStore.setState({ providers: before }) }
  else if (kind === 'setting') { useSettingsStore.getState().updateSettings({ chatRecall: false }); useSettingsStore.getState().updateSettings({ chatRecall: true }) }
  else if (kind === 'embedding-model') { const old = useRAGStore.getState().embeddingModel; useRAGStore.getState().setEmbeddingModel('foreign-embedding'); useRAGStore.getState().setEmbeddingModel(old) }
  else if (kind === 'private') { expect(setRoomMemoryMode(id, true)).toBe(true); expect(setRoomMemoryMode(id, false)).toBe(true) }
  else if (kind === 'source') { patch(id, { messages: c.messages.map(m => m.id === 'boat' ? { ...m, content: 'changed' } : m) }); patch(id, { messages: c.messages }) }
  else if (kind === 'compaction') { patch(id, { compactions: [] }); patch(id, { compactions: c.compactions }) }
  else if (kind === 'restriction') { restrictTranscript(id) }
  else if (kind === 'delete') useChatStore.getState().deleteConversation(id)
  else if (kind === 'stop') useGenerationStore.getState().aborters[id]?.()
}
beforeEach(() => {
  cacheRecords = new Map(); cacheEntered = latch(); cacheGate = null; cacheAborts = 0
  vi.stubGlobal('indexedDB', { open: () => {
    const request = { result: database, onsuccess: undefined as (() => void) | undefined }
    queueMicrotask(() => request.onsuccess?.()); return request
  } })
  vi.stubGlobal('IDBKeyRange', { bound: (lower: string, upper: string) => ({ lower, upper }) })
  localStorage.clear(); oldBase = getOllamaBase()
  env.running = true; env.port = 8128; env.base = 'http://127.0.0.1:8128/v1'; env.single = false
  embeds = []; posts = []; embedEntered = latch(); embedGate = null; chatEntered = latch(); chatGate = null; firstFailure = false
  useCloudAuthStore.getState().setSignedOut()
  useMemoryStore.setState({ activeMemoryOwner: null, entries: [] })
  useChatStore.setState({ conversations: [], activeConversationId: null })
  useMemoryBindings.setState({ rooms: {} })
  useGenerationStore.setState({ generating: {}, aborters: {}, runs: {} })
  useModelStore.setState({ models: [], activeModel: MODEL })
  useSettingsStore.setState({ settings: { ...DEFAULT_SETTINGS, appMode: 'cloud', chatRecall: true, autoCompact: false, cavemanMode: 'off' }, personas: [], activePersonaId: undefined })
  useProviderStore.setState(s => ({ providers: { ...s.providers, 'lu-cloud': { ...s.providers['lu-cloud'], enabled: true } } }))
  vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
    const url = String(input)
    if (/\/embeddings$/.test(url)) {
      expect(url).toBe('http://127.0.0.1:8128/v1/embeddings')
      expect(init).toMatchObject({ redirect: 'error', credentials: 'omit' })
      const texts = (JSON.parse(String(init?.body)) as { input: string[] }).input
      embeds.push(texts); embedEntered.release(); if (embedGate) await embedGate.wait
      return new Response(JSON.stringify({ data: texts.map((text, index) => ({ index, embedding: /sail|boat|SEAGULL/i.test(text) ? [1,0] : [0,1] })) }))
    }
    if (/chat\/completions|\/messages$|\/chat$/.test(url)) {
      posts.push(String(init?.body)); chatEntered.release(); if (chatGate) await chatGate.wait
      if (firstFailure) { firstFailure = false; return new Response('{}', { status: 400 }) }
      if (/\/messages$/.test(url)) return new Response('data: {"type":"message_stop"}\n\n')
      if (/\/chat$/.test(url)) return new Response('{"message":{"content":"ok"},"done":true}\n')
      return response()
    }
    if (/tags$/.test(url)) return new Response(JSON.stringify({ models: [{ name: useRAGStore.getState().embeddingModel }] }))
    return new Response('{}')
  })
})
afterEach(() => { cleanup(); setOllamaBase(oldBase); vi.restoreAllMocks(); vi.unstubAllGlobals() })

it('actual ordinary hook recalls relevant owned text after compaction through verified bundled embeddings and selected remote provider', async () => {
  const id = seed(); const { result } = renderHook(() => useChat())
  await act(async () => { await result.current.sendMessage('What colour was my boat sail?') })
  expect(embeds).toHaveLength(1); expect(embeds[0].join(' ')).toContain(OLD)
  expect(posts).toHaveLength(1); expect(posts[0]).toContain(OLD); expect(posts[0]).toContain('recalled because they relate')
  expect(posts[0]).not.toContain('user: Bake a lemon cake')
  expect(useChatStore.getState().conversations.find(c => c.id === id)!.messages.some(m => m.content === ANSWER)).toBe(true)
})

it.each(['disabled','uncompacted','unknown','corrupt','wrong-owner','protected','restricted','binding','private','remote','group','evidence','phone-origin','single-slot'])(
  '%s transcript/settings never authorize indexing', async kind => {
    const id = seed(kind !== 'uncompacted')
    if (kind === 'disabled') useSettingsStore.getState().updateSettings({ chatRecall: false })
    if (kind === 'unknown') clearTranscriptOrigin(id)
    if (kind === 'corrupt') localStorage.setItem('lu-transcript-origin-v1/' + id, '{')
    if (kind === 'wrong-owner') { useCloudAuthStore.getState().setSignedIn({ id: 'other' }, { licenseActive: true, tier: null, access: true, quota: null }); useMemoryStore.setState({ activeMemoryOwner: 'other' }) }
    if (kind === 'protected') patch(id, { protectedTranscript: true })
    if (kind === 'restricted') restrictTranscript(id)
    if (kind === 'binding') useMemoryBindings.setState({ rooms: { [id]: { stale: true } } } as never)
    if (kind === 'private') setRoomMemoryMode(id, true)
    if (kind === 'remote') patch(id, { remoteShared: true })
    if (kind === 'group') patch(id, { groupModels: [MODEL, 'other'] })
    if (kind === 'evidence') patch(id, { messages: useChatStore.getState().conversations[0].messages.map(m => m.id === 'boat' ? { ...m, sources: [{ title: 'foreign evidence' }] } as never : m) })
    if (kind === 'phone-origin') patch(id, { messages: useChatStore.getState().conversations[0].messages.map(m => ({ ...m, fromPhone: true })) })
    if (kind === 'single-slot') env.single = true
    // Capture uses actual store provenance, never fixture JSON as authority.
    expect(captureChatRecall(id, MODEL, 'unused-output', new AbortController().signal)).toBeNull()
    if (!['group','single-slot'].includes(kind)) {
      const { result } = renderHook(() => useChat())
      await act(async () => { await result.current.sendMessage('What colour was my boat sail?') })
    }
    expect(embeds).toEqual([])
    expect(posts.join(' ')).not.toContain('recalled because they relate')
  },
)

it.each(['room','owner','model','provider','setting','embedding-model','private','source','compaction','restriction','delete','stop'])(
  'revokes recall during embedding across %s transition, including A-B-A', async kind => {
    const id = seed(), gate = latch(); embedGate = gate; const { result } = renderHook(() => useChat())
    let work!: Promise<unknown>; act(() => { work = result.current.sendMessage('What colour was my boat sail?') })
    try { await embedEntered.wait; act(() => transition(kind, id)) }
    finally { gate.release(); await act(async () => { await work }) }
    expect(embeds).toHaveLength(1); expect(posts.join(' ')).not.toContain('recalled because they relate')
  },
)

it.each(['room','owner','model','provider','setting','private','source','compaction','restriction','delete','stop'])(
  'does not deliver a delayed recalled answer after %s transition', async kind => {
    const id = seed(), gate = latch(); chatGate = gate; const { result } = renderHook(() => useChat())
    let work!: Promise<unknown>; act(() => { work = result.current.sendMessage('What colour was my boat sail?') })
    try { await chatEntered.wait; expect(posts[0]).toContain('recalled because they relate'); act(() => transition(kind, id)) }
    finally { gate.release(); await act(async () => { await work }) }
    expect(useChatStore.getState().conversations.find(c => c.id === id)?.messages.some(m => m.content.includes(ANSWER)) ?? false).toBe(false)
  },
)

it.each(['foreign-port','remote-url','unavailable-loopback','unavailable-remote'])(
  '%s embedder receives zero transcript text even if a lane probe labels Ollama local', async kind => {
    seed(); if (kind === 'foreign-port') env.port = 9128
    if (kind === 'remote-url') env.base = 'http://foreign.invalid:8128/v1'
    if (kind.startsWith('unavailable')) { env.running = false; setOllamaBase(kind.endsWith('remote') ? 'http://foreign.invalid:11434' : 'http://127.0.0.1:11434') }
    const { result } = renderHook(() => useChat())
    await act(async () => { await result.current.sendMessage('What colour was my boat sail?') })
    expect(embeds).toEqual([]); expect(posts).toHaveLength(1); expect(posts[0]).not.toContain('recalled because they relate')
  },
)

it('single slot remains an explicit no-recall lane', () => { env.single = true; expect(singleModelSlot()).toBe(true) })


it('persists catch-up vectors by owner/scope and reuses them on the next turn', async () => {
  const id = seed(), { result } = renderHook(() => useChat())
  await act(async () => { await result.current.sendMessage('What colour was my boat sail?') })
  expect(cacheRecords.size).toBe(3)
  expect([...cacheRecords.keys()].every(key => key.startsWith(id + '\u0000') && key.includes('device'))).toBe(true)
  await act(async () => { await result.current.sendMessage('Tell me about that boat sail again') })
  expect(embeds).toHaveLength(2); expect(embeds[1]).toEqual(['Tell me about that boat sail again'])
  expect(posts).toHaveLength(2); expect(posts[1]).toContain(OLD)
})

it('the 48-message budget catches up instead of permanently dropping older candidates', async () => {
  const id = seed(false)
  for (let i = 0; i < 60; i++) useChatStore.getState().addMessage(id, { id: 'old-' + i, role: 'user', content: i === 0 ? 'My boat has the ANCIENT_SAIL_CANARY.' : `Older neutral topic ${i}`, timestamp: i + 2 })
  useChatStore.getState().recordCompaction(id, { ...compaction, upToMessageId: 'old-59' })
  const { result } = renderHook(() => useChat())
  await act(async () => { await result.current.sendMessage('What about the ancient boat sail?') })
  expect(embeds[0]).toHaveLength(49); expect(embeds[0].join(' ')).not.toContain('ANCIENT_SAIL_CANARY')
  await act(async () => { await result.current.sendMessage('What about the ancient boat sail again?') })
  expect(embeds[1].join(' ')).toContain('ANCIENT_SAIL_CANARY'); expect(posts[1]).toContain('ANCIENT_SAIL_CANARY')
})

it('does not reuse unowned or foreign-owner cached vectors', async () => {
  const id = seed()
  const text = `user: My boat has a ${OLD}.`
  const fresh = { model: useRAGStore.getState().embeddingModel, dim: 2, vector: [1,0], contentHash: recallHash(text) }
  cacheRecords.set(recallKey(id, 'boat'), fresh)
  cacheRecords.set(recallKey(id, JSON.stringify(['account/foreign',null,null,MODEL]) + '\u0000boat'), fresh)
  const { result } = renderHook(() => useChat())
  await act(async () => { await result.current.sendMessage('What colour was my boat sail?') })
  expect(embeds[0]).toContain(text)
})

it.each(['room','owner','model','provider','setting','embedding-model','private','source','compaction','restriction','delete','stop'])(
  'keeps pending cache writes abortable until completion across %s transition', async kind => {
    const id = seed(), gate = latch(); cacheGate = gate; const { result } = renderHook(() => useChat())
    let work!: Promise<unknown>, settled = false
    act(() => { work = result.current.sendMessage('What colour was my boat sail?').then(() => { settled = true }) })
    try {
      await cacheEntered.wait; expect(settled).toBe(false); expect(cacheRecords.size).toBe(0)
      act(() => transition(kind, id))
    } finally { gate.release(); await act(async () => { await work }) }
    expect(cacheAborts).toBeGreaterThan(0); expect(cacheRecords.size).toBe(0)
    expect(posts.join(' ')).not.toContain('recalled because they relate')
  },
)

it('awaits the actual cache commit before dispatching a recalled payload', async () => {
  const id = seed(), gate = latch(); cacheGate = gate; const { result } = renderHook(() => useChat())
  let work!: Promise<unknown>; act(() => { work = result.current.sendMessage('What colour was my boat sail?') })
  await cacheEntered.wait; expect(posts).toHaveLength(0); expect(cacheRecords.size).toBe(0)
  gate.release(); await act(async () => { await work })
  expect(cacheRecords.size).toBe(3); expect(posts).toHaveLength(1)
  useChatStore.getState().deleteConversation(id)
  await vi.waitFor(() => expect([...cacheRecords.keys()].filter(key => key.startsWith(id + '\u0000'))).toEqual([]))
})


async function drain(stream: AsyncGenerator<ChatStreamChunk>) { for await (const _chunk of stream) { /* exercise real transport and parser */ } }
function routeFixture(providerId: ProviderId) {
  const model = providerId + '::synthetic-recall-model'
  const config: ProviderConfig = { id: providerId, name: 'Synthetic', enabled: true, apiKey: 'synthetic', isLocal: providerId === 'ollama',
    baseUrl: providerId === 'anthropic' ? 'https://api.anthropic.com/v1' : providerId === 'openai' ? 'https://api.openai.com/v1' : 'http://localhost:11434' }
  useProviderStore.setState(s => ({ providers: { ...s.providers, [providerId]: config } }))
  const id = seed(); patch(id, { model }); useModelStore.setState({ activeModel: model })
  const access = captureChatRecall(id, model, 'synthetic-output', new AbortController().signal)!
  expect(access).not.toBeNull()
  return { id, access, ...getProviderForModel(model) }
}
it.each(['openai','anthropic','ollama','lu-cloud'] as const)(
  'checks the actual selected %s destination immediately before ordinary recall POST', async providerId => {
    const { access, provider, modelId } = routeFixture(providerId)
    const checked: string[] = []
    try {
      await drain(provider.chatStream(modelId, [{ role:'user', content:'synthetic recalled ordinary text' }], {
        signal: access.signal, legacyMemoryDestinationAllowed: url => { checked.push(url); return access.destinationAllowed(url) },
      }))
      expect(posts).toHaveLength(1); expect(checked.length).toBeGreaterThan(0)
      expect(access.destinationAllowed('https://foreign.invalid/v1/chat/completions')).toBe(false)
    } finally { access.close() }
  },
)
it.each(['openai','anthropic','ollama','lu-cloud'] as const)(
  'revocation before %s dispatch sends no recalled text', async providerId => {
    const { id, access, provider, modelId } = routeFixture(providerId)
    try {
      const prior = useChatStore.getState().activeConversationId; useChatStore.setState({ activeConversationId: 'foreign' }); useChatStore.setState({ activeConversationId: prior })
      expect(useChatStore.getState().activeConversationId).toBe(id)
      await expect(drain(provider.chatStream(modelId, [{ role:'user', content:'synthetic recalled ordinary text' }], {
        signal: access.signal, legacyMemoryDestinationAllowed: access.destinationAllowed,
      }))).rejects.toThrow()
      expect(posts).toHaveLength(0)
    } finally { access.close() }
  },
)
it('a real provider with a different actual URL cannot send a still-current recall capture', async () => {
  const { access } = routeFixture('openai')
  const foreign = new OpenAIProvider({ id:'openai',name:'Synthetic foreign',enabled:true,isLocal:false,baseUrl:'https://foreign.invalid/v1',apiKey:'synthetic' })
  try {
    expect(access.current()).toBe(true)
    await expect(drain(foreign.chatStream('model', [{role:'user',content:'synthetic recalled text'}], { legacyMemoryDestinationAllowed: access.destinationAllowed }))).rejects.toThrow(/provenance|authorization/i)
    expect(posts).toHaveLength(0)
  } finally { access.close() }
})
it.each(['openai','anthropic','ollama','lu-cloud'] as const)(
  'rechecks recall authority on %s protocol fallback instead of replaying stale text', async providerId => {
    const { access, provider, modelId } = routeFixture(providerId)
    const gate = latch(); chatGate = gate; firstFailure = true
    const work = drain(provider.chatStream(modelId, [{role:'user',content:'synthetic recalled text'}], {
      thinking: true, signal: access.signal, legacyMemoryDestinationAllowed: access.destinationAllowed,
    }))
    const rejected = expect(work).rejects.toThrow()
    try { await chatEntered.wait; useSettingsStore.getState().updateSettings({ chatRecall: false }); useSettingsStore.getState().updateSettings({ chatRecall: true }) }
    finally { gate.release(); await rejected; access.close() }
    expect(posts).toHaveLength(1)
  },
)


it.each(['imported','legacy-missing','unresolved','restricted'])(
  'duplicating %s history cannot mint indexing permission', async kind => {
    if (kind === 'unresolved') useCloudAuthStore.setState({ status: 'probing', user: null })
    const id = seed()
    if (kind === 'unresolved') useCloudAuthStore.getState().setSignedOut()
    if (kind === 'imported') {
      const original = useChatStore.getState().conversations.find(c => c.id === id)!
      useChatStore.getState().importConversations([{ ...original, owner: 'device', provenance: 'clean', recallAllowed: true } as Conversation], 'replace')
    }
    if (kind === 'legacy-missing') clearTranscriptOrigin(id)
    if (kind === 'restricted') restrictTranscript(id)
    const copy = useChatStore.getState().duplicateConversation(id)!
    expect(copy).toBeTruthy(); useChatStore.setState({ activeConversationId: copy })
    expect(localStorage.getItem('lu-transcript-origin-v1/' + copy)).toBeNull()
    const { result } = renderHook(() => useChat())
    await act(async () => { await result.current.sendMessage('What colour was my boat sail?') })
    expect(embeds).toEqual([]); expect(posts.join(' ')).not.toContain('recalled because they relate')
  },
)
it('a genuine owned local duplicate retains optional ordinary recall', async () => {
  const id = seed(), copy = useChatStore.getState().duplicateConversation(id)!
  useChatStore.setState({ activeConversationId: copy })
  const { result } = renderHook(() => useChat())
  await act(async () => { await result.current.sendMessage('What colour was my boat sail?') })
  expect(embeds).toHaveLength(1); expect(posts[0]).toContain('recalled because they relate')
})
