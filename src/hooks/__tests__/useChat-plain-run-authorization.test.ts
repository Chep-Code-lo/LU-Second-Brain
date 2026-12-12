// @vitest-environment jsdom
import { act, renderHook, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { useChat } from '../useChat'
import { useChatStore } from '../../stores/chatStore'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { useModelStore } from '../../stores/modelStore'
import { useSettingsStore } from '../../stores/settingsStore'
import { useProviderStore } from '../../stores/providerStore'
import { useGenerationStore } from '../../stores/generationStore'
import { useMemoryStore } from '../../stores/memoryStore'
import { setRoomMemoryMode, useMemoryBindings } from '../../lib/memory-policy-session'
import { restrictTranscript } from '../../lib/transcript-lineage'
import { DEFAULT_SETTINGS } from '../../lib/constants'

vi.mock('../../api/cloud/supabase', () => ({ getAccessToken: async () => 'synthetic-session-token' }))
vi.mock('../../lib/ttsBridge', () => ({ autoSpeak: vi.fn() }))
vi.mock('../../api/vram-handoff', () => ({ requestGenerationCancel: vi.fn() }))
vi.mock('../useMemory', () => ({
  useMemory: () => ({ extractAndSave: vi.fn(async () => {}) }),
  extractMemoriesFromPair: vi.fn(async () => {}),
}))

const MODEL = 'lu-cloud::zai-org/GLM-5.3'
const CANARY = 'SYNTHETIC_LATE_PLAIN_REPLY_MUST_NOT_BE_DELIVERED'
function reply() {
  return new Response(`data: ${JSON.stringify({ choices: [{ delta: { content: CANARY }, finish_reason: 'stop' }] })}\n\ndata: [DONE]\n\n`,
    { headers: { 'content-type': 'text/event-stream' } })
}
function latch() {
  let release!: () => void
  const wait = new Promise<void>(resolve => { release = resolve })
  return { wait, release }
}
beforeEach(() => {
  useCloudAuthStore.getState().setSignedOut()
  useChatStore.setState({ conversations: [], activeConversationId: null })
  useGenerationStore.setState({ generating: {}, aborters: {}, runs: {} })
  useMemoryStore.setState({ activeMemoryOwner: null, entries: [] })
  useMemoryBindings.setState({ rooms: {} })
  useModelStore.setState({ models: [], activeModel: MODEL })
  useSettingsStore.setState({ settings: { ...DEFAULT_SETTINGS, appMode: 'cloud', cavemanMode: 'off' } })
  useProviderStore.setState(state => ({ providers: { ...state.providers,
    'lu-cloud': { ...state.providers['lu-cloud'], enabled: true } } }))
})
afterEach(() => vi.restoreAllMocks())

function seed() { return useChatStore.getState().createConversation(MODEL, '') }
function roundTrip(kind: string, id: string) {
  if (kind === 'owner') {
    const previous = useCloudAuthStore.getState()
    useCloudAuthStore.setState({ status: 'signed-in', user: { id: 'synthetic-other-owner' } })
    useCloudAuthStore.setState(previous)
  } else if (kind === 'route') {
    const previous = useProviderStore.getState().providers
    useProviderStore.setState({ providers: { ...previous, 'lu-cloud': { ...previous['lu-cloud'], baseUrl: 'https://synthetic.invalid/v1' } } })
    useProviderStore.setState({ providers: previous })
  } else if (kind === 'model') {
    useModelStore.setState({ activeModel: 'synthetic-other-model' })
    useModelStore.setState({ activeModel: MODEL })
  } else if (kind === 'memory-config') {
    const previous = useMemoryStore.getState().settings
    useMemoryStore.setState({ settings: { ...previous, injectEnabled: false } })
    useMemoryStore.setState({ settings: previous })
  } else if (kind === 'memory-off') {
    const room = useChatStore.getState().conversations.find(c => c.id === id)!
    useChatStore.setState(state => ({ conversations: state.conversations.map(c => c.id === id ? { ...c, memoryOff: true } : c) }))
    useChatStore.setState(state => ({ conversations: state.conversations.map(c => c.id === id ? { ...c, memoryOff: room.memoryOff } : c) }))
  } else if (kind === 'private') {
    expect(setRoomMemoryMode(id, true)).toBe(true)
    expect(setRoomMemoryMode(id, false)).toBe(true)
  } else {
    const room = useChatStore.getState().conversations.find(c => c.id === id)!
    const change = kind === 'project' ? { memoryScope: 'project:synthetic-other' } : { personaEnabled: !room.personaEnabled }
    useChatStore.setState(state => ({ conversations: state.conversations.map(c => c.id === id ? { ...c, ...change } : c) }))
    useChatStore.setState(state => ({ conversations: state.conversations.map(c => c.id === id
      ? { ...c, memoryScope: room.memoryScope, personaEnabled: room.personaEnabled } : c) }))
  }
}

it.each(['owner', 'route', 'model', 'private', 'project', 'persona', 'memory-off', 'memory-config'])(
  'clean plain text cannot deliver a delayed reply after a %s round trip', async kind => {
    const gate = latch(), entered = latch(), bodies: string[] = []
    const id = seed()
    const { result } = renderHook(() => useChat())
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      if (!String(input).includes('/chat/completions')) return new Response('{}')
      bodies.push(String(init?.body)); entered.release(); await gate.wait; return reply()
    })
    let done!: Promise<unknown>
    act(() => { done = result.current.sendMessage('Synthetic ordinary text request') })
    try {
      await entered.wait
      act(() => roundTrip(kind, id))
    } finally { gate.release(); await act(async () => { await done }) }
    expect(bodies).toHaveLength(1)
    const history = useChatStore.getState().conversations.find(c => c.id === id)!.messages
    expect(history.some(message => message.content.includes(CANARY))).toBe(false)
  },
)

it('owner round trip during asynchronous setup never dispatches an ordinary text request', async () => {
  const id = seed(), requests: string[] = []
  const { result } = renderHook(() => useChat())
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
    if (String(input).includes('/chat/completions')) requests.push(String(input))
    return reply()
  })
  await act(async () => {
    const done = result.current.sendMessage('Synthetic setup-bound text request')
    roundTrip('owner', id)
    await done
  })
  expect(requests).toHaveLength(0)
})

it('a newly restricted transcript cannot deliver a delayed plain reply even while its tab stays active', async () => {
  const gate = latch(), entered = latch(), id = seed()
  const { result } = renderHook(() => useChat())
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
    if (!String(input).includes('/chat/completions')) return new Response('{}')
    entered.release(); await gate.wait; return reply()
  })
  let done!: Promise<unknown>
  act(() => { done = result.current.sendMessage('Synthetic initially clean text') })
  try { await entered.wait; expect(restrictTranscript(id)).toBe(true) }
  finally { gate.release(); await act(async () => { await done }) }
  expect(useChatStore.getState().conversations.find(c => c.id === id)!.messages.some(m => m.content.includes(CANARY))).toBe(false)
})

it('a clean background plain turn never borrows the visible tab transcript or model request', async () => {
  const gate = latch(), entered = latch(), bodies: string[] = [], id = seed()
  const { result } = renderHook(() => useChat())
  vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
    if (!String(input).includes('/chat/completions')) return new Response('{}')
    bodies.push(String(init?.body)); entered.release(); await gate.wait; return reply()
  })
  let done!: Promise<unknown>
  act(() => { done = result.current.sendMessage('Synthetic owned plain request') })
  await entered.wait
  let other = ''
  act(() => {
    other = seed()
    useChatStore.getState().addMessage(other, { id: 'foreign-message', role: 'user', content: 'FOREIGN_VISIBLE_TAB_CANARY', timestamp: 1 })
  })
  gate.release(); await act(async () => { await done })
  expect(bodies).toHaveLength(1); expect(bodies[0]).not.toContain('FOREIGN_VISIBLE_TAB_CANARY')
  await waitFor(() => expect(useChatStore.getState().conversations.find(c => c.id === id)!.messages.some(m => m.content.includes(CANARY))).toBe(true))
  expect(useChatStore.getState().conversations.find(c => c.id === other)!.messages.some(m => m.content.includes(CANARY))).toBe(false)
})
