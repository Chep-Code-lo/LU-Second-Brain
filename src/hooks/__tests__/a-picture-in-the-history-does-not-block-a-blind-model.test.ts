/**
 * @vitest-environment jsdom
 *
 * A13 box run (22.10.2026): after a picture was attached for an edit, every
 * later plain message of the chat to a model without eyes was refused with
 * "This model can't read images", although nothing new was attached: the
 * picture rode along in the history. Driven through the real
 * `useChat().sendMessage` with only the network replaced.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { renderHook, act } from '@testing-library/react'

vi.mock('../../api/cloud/supabase', () => ({ getAccessToken: async () => 'session-token-abc' }))
vi.mock('../../api/rag', () => ({
  retrieveContext: async () => ({ context: { chunks: [], query: '', documentIds: [] }, scoredChunks: [] }),
  generateEmbeddings: async () => [[0.1, 0.2]],
}))
vi.mock('../../lib/ttsBridge', () => ({ autoSpeak: () => {} }))
vi.mock('../../api/vram-handoff', () => ({ requestGenerationCancel: () => {} }))
vi.mock('../useMemory', () => ({
  useMemory: () => ({ extractAndSave: async () => {} }),
  extractMemoriesFromPair: async () => {},
}))
vi.mock('../../lib/run-lane-of-model', () => ({
  laneOf: () => 'cloud',
  currentLaneFacts: () => ({ openaiSlotIsLocal: true, ollamaBaseIsLocal: true }),
}))

import { useMemoryStore, __setMemoryEmbedFn } from '../../stores/memoryStore'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { setRoomMemoryMode } from '../../lib/memory-policy-session'
import { canReuseTranscript, lineageNotice } from '../../lib/transcript-lineage'
import { useChatNoticeStore } from '../../stores/chatNoticeStore'
import { exportAsJSON } from '../../lib/chat-export'
import { runCompactForConversation } from '../../lib/run-compact-command'
vi.mock('../../lib/context-compaction', async importOriginal => ({
  ...await importOriginal<typeof import('../../lib/context-compaction')>(),
  getChatWindowTokens: async () => 8192,
}))
vi.mock('../../api/engine', async importOriginal => ({
  ...await importOriginal<typeof import('../../api/engine')>(),
  bundledEngineStatus: async () => ({running:true,port:8127}),
}))
import { useChat } from '../useChat'
import { useChatStore } from '../../stores/chatStore'
import { useModelStore } from '../../stores/modelStore'
import { useSettingsStore } from '../../stores/settingsStore'
import { useProviderStore } from '../../stores/providerStore'
import { useGenerationStore } from '../../stores/generationStore'
import { useAgentModeStore } from '../../stores/agentModeStore'
import { useAgentTaskStore } from '../../stores/agentTaskStore'
import { useAgentLoopStore } from '../../stores/agentLoopStore'
import { __resetRunLanesForTests } from '../../lib/run-lanes'
import { __resetRunStopsForTests } from '../../lib/run-stop'
import { DEFAULT_SETTINGS, BUILT_IN_PERSONAS } from '../../lib/constants'
import { toolRegistry, registerBuiltinTools } from '../../api/mcp'

const A = 'openai::model-a'

interface WireMessage { role: string; content: string }
interface Request { model: string; messages: WireMessage[] }
let requests: Request[] = []

beforeEach(() => {
  requests = []
  __setMemoryEmbedFn(async () => [])
  useCloudAuthStore.setState({status:'signed-out',user:null})
  useMemoryStore.setState({entries:[],activeMemoryOwner:null})
  registerBuiltinTools(toolRegistry)
  __resetRunLanesForTests()
  __resetRunStopsForTests()
  useChatStore.setState({ conversations: [], activeConversationId: null })
  useGenerationStore.setState({ generating: {}, aborters: {}, runs: {} })
  useAgentModeStore.setState({ agentModeActive: {} })
  useAgentTaskStore.setState({ byConv: {} })
  useAgentLoopStore.setState({ loops: {} })
  useModelStore.setState({ models: [], activeModel: A })
  useSettingsStore.setState({
    settings: { ...DEFAULT_SETTINGS, appMode: 'local', cavemanMode: 'off', personasEnabled: true },
    personas: [...BUILT_IN_PERSONAS],
  })
  useProviderStore.setState((s) => ({
    providers: { ...s.providers, openai: { ...s.providers.openai, enabled: true } },
  }))
  vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
    if (!String(input).includes('/chat/completions')) return new Response('{}', { status: 200 })
    const body = JSON.parse(String((init as RequestInit).body)) as Request
    requests.push(body)
    const text = body.model === 'model-b' ? 'I examined the body.' : 'The butler did it.'
    return new Response(`data: ${JSON.stringify({ choices: [{ delta: { content: text } }] })}\n\ndata: [DONE]\n\n`, {
      status: 200, headers: { 'content-type': 'text/event-stream' },
    })
  })
})
afterEach(() => {__setMemoryEmbedFn(); vi.restoreAllMocks()})


async function send(text: string) {
  const { result } = renderHook(() => useChat())
  await act(async () => { await result.current.sendMessage(text) })
}


const PIXELS = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=='

function chatWithAnEarlierPicture(model: string): string {
  useModelStore.setState({ models: [], activeModel: model })
  const convId = useChatStore.getState().createConversation(model, '')
  useChatStore.getState().setActiveConversation(convId)
  useChatStore.setState((s) => ({
    conversations: s.conversations.map((c) => (c.id !== convId ? c : {
      ...c,
      messages: [
        { id: 'u1', role: 'user', content: 'make it snow [Attached image: attachment 1 ("me.png")]', timestamp: 1, images: [{ name: 'me.png', mimeType: 'image/png', data: PIXELS }] },
        { id: 'a1', role: 'assistant', content: 'Done, the picture is above.', timestamp: 2 },
      ],
    })),
  }))
  return convId
}

describe('transcript egress through the real send hook', () => {
  it.each([A,'openai::llava-v1.6'])('holds historical image-derived text and pixels for %s', async model => {
    chatWithAnEarlierPicture(model)
    await send('describe the earlier picture')
    expect(requests).toEqual([])
    expect(useChatNoticeStore.getState().notices.some(n => n.text === lineageNotice)).toBe(true)
  })
  it('delivers an ordinary clean chat to a configured remote destination', async () => {
    useProviderStore.setState(s => ({providers:{...s.providers,openai:{...s.providers.openai,baseUrl:'https://fixture.invalid/v1',managed:false}}}))
    useChatStore.getState().createConversation(A,'')
    await send('Synthetic plain request')
    expect(requests).toHaveLength(1)
    expect(JSON.stringify(requests)).toContain('Synthetic plain request')
  })
  it('retains a local memory dependency across deletion, remote resend, compaction and export', async () => {
    useProviderStore.setState(s => ({providers:{...s.providers,openai:{...s.providers.openai,baseUrl:'http://127.0.0.1:8127/v1',managed:true}}}))
    const id = useChatStore.getState().createConversation(A,'')
    expect(setRoomMemoryMode(id,false)).toBe(true)
    const memory = useMemoryStore.getState().addMemory({title:'Synthetic tea',content:'Synthetic oolong preference',description:'Test fact',tags:[],type:'user',source:'fixture'})
    expect(memory).toBeTruthy()
    const read = vi.spyOn(useMemoryStore.getState(),'getMemoryContextAsync')
    await send('Synthetic tea')
    expect(read).toHaveBeenCalledOnce()
    expect(await read.mock.results[0].value).toMatchObject({memoryIds:[memory]})
    expect(requests).toHaveLength(1)
    const payload = requests[0].messages
    expect(payload.filter(m => m.role==='user').map(m => m.content)).toEqual(expect.arrayContaining([expect.stringContaining('Synthetic oolong preference')]))
    expect(payload.filter(m => m.role==='system').map(m => m.content).join('')).not.toContain('Synthetic oolong preference')
    const conv = useChatStore.getState().conversations.find(c => c.id === id)!
    expect(canReuseTranscript(conv)).toBe(false)
    useMemoryStore.getState().removeMemory(memory)
    useProviderStore.setState(s => ({providers:{...s.providers,openai:{...s.providers.openai,baseUrl:'https://fixture.invalid/v1',managed:false}}}))
    await send('Repeat your answer')
    expect(requests).toHaveLength(1)
    expect(await runCompactForConversation({conversationId:id,activeModel:A,trigger:'manual'})).toMatchObject({ok:false,reason:'protected-transcript'})
    expect(() => exportAsJSON(conv)).toThrow(/protected/)
    expect(requests).toHaveLength(1)
  })
})
