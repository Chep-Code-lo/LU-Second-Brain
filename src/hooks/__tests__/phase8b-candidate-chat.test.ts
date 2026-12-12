// @vitest-environment jsdom
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, renderHook } from '@testing-library/react'
vi.hoisted(() => { vi.stubGlobal('__LU_PHASE8B_MANUAL_FIRST__', true) })
const extraction = vi.hoisted(() => vi.fn(async () => { throw new Error('candidate must not extract') }))
vi.mock('../useMemory', () => ({ useMemory: () => ({ extractAndSave: extraction }), extractMemoriesFromPair: extraction }))
vi.mock('../../api/cloud/supabase', () => ({ getAccessToken: async () => 'synthetic-token' }))
vi.mock('../../lib/ttsBridge', () => ({ autoSpeak: () => {} }))
vi.mock('../../api/vram-handoff', () => ({ requestGenerationCancel: () => {} }))
vi.mock('../../api/workspace-slug', () => ({ resolveChatWorkspaceSlug: async () => 'synthetic-phase8b' }))
vi.mock('../../api/rag', () => ({ retrieveContext: async () => ({ context: { chunks: [], query: '', documentIds: [] }, scoredChunks: [] }), generateEmbeddings: vi.fn(async () => [[0.1]]) }))
vi.mock('../../lib/context-compaction', async original => ({ ...(await original<typeof import('../../lib/context-compaction')>()), getModelMaxTokens: async () => 8192, getChatWindowTokens: async () => 8192 }))
import { useChat } from '../useChat'
import { useAgentChat } from '../useAgentChat'
import { useCodex } from '../useCodex'
import { useChatStore } from '../../stores/chatStore'
import { useModelStore } from '../../stores/modelStore'
import { useProviderStore } from '../../stores/providerStore'
import { useSettingsStore } from '../../stores/settingsStore'
import { useGenerationStore } from '../../stores/generationStore'
import { useAgentModeStore } from '../../stores/agentModeStore'
import { useAgentTaskStore } from '../../stores/agentTaskStore'
import { useAgentLoopStore } from '../../stores/agentLoopStore'
import { useCodexStore } from '../../stores/codexStore'
import { useMemoryStore } from '../../stores/memoryStore'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { setRoomMemoryMode, useMemoryBindings } from '../../lib/memory-policy-session'
import { DEFAULT_SETTINGS } from '../../lib/constants'
import { __resetRunStopsForTests } from '../../lib/run-stop'
import { __resetRunLanesForTests } from '../../lib/run-lanes'
import { registerBuiltinTools, toolRegistry } from '../../api/mcp'

const MODEL = 'lu-cloud::zai-org/GLM-5.3', answer = 'Synthetic visible answer. '.repeat(7)
const payloads: string[] = []
beforeEach(() => {
  __resetRunStopsForTests(); __resetRunLanesForTests(); registerBuiltinTools(toolRegistry)
  extraction.mockClear(); payloads.length = 0
  useCloudAuthStore.setState({ status: 'signed-out', user: null })
  useMemoryBindings.setState({ rooms: {} })
  useChatStore.setState({ conversations: [], activeConversationId: null })
  useGenerationStore.setState({ generating: {}, aborters: {}, runs: {} })
  useAgentModeStore.setState({ agentModeActive: {} })
  useAgentTaskStore.setState({ byConv: {} }); useAgentLoopStore.setState({ loops: {} })
  useCodexStore.setState({ sendsInFlight: 0, threads: {}, workingDirectory: '', chatMode: 'lu' })
  useModelStore.setState({ models: [], activeModel: MODEL })
  useSettingsStore.setState({ settings: { ...DEFAULT_SETTINGS, appMode: 'cloud', cavemanMode: 'off', smallModelMode: false } })
  useProviderStore.setState(s => ({ providers: { ...s.providers, 'lu-cloud': { ...s.providers['lu-cloud'], enabled: true } } }))
  useMemoryStore.setState(s => ({ entries: [{ id: 'fixture-memory', type: 'user', title: 'Protected synthetic fixture', description: 'fixture', content: 'candidate-context-marker', tags: [], source: 'manual', createdAt: 1, updatedAt: 1 }], activeMemoryOwner: null, memoryCollectionRevision: 0, settings: { ...s.settings, autoExtractEnabled: true, autoExtractInAllModes: true } }))
  vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
    if (!String(input).includes('/chat/completions')) return new Response('{}', { status: 200 })
    payloads.push(String(init?.body ?? ''))
    return new Response(`data: ${JSON.stringify({ choices: [{ delta: { content: answer } }] })}\n\ndata: [DONE]\n\n`, { status: 200, headers: { 'content-type': 'text/event-stream' } })
  })
})
afterEach(() => { cleanup(); vi.restoreAllMocks() })

for (const mode of ['plain', 'agent', 'codex'] as const) test(`candidate ${mode} real hook finishes a visible mocked turn without memory context or extraction`, async () => {
  const id = useChatStore.getState().createConversation(MODEL, '', mode === 'codex' ? 'codex' : 'lu')
  useChatStore.getState().setActiveConversation(id)
  if (mode === 'agent') useAgentModeStore.getState().setAgentModeActive(id, true)
  expect(setRoomMemoryMode(id, false)).toBe(true)
  const before = useMemoryStore.getState().entries
  const hook = renderHook(() => ({ plain: useChat(), agent: useAgentChat(), codex: useCodex() }))
  await act(async () => {
    if (mode === 'plain') await hook.result.current.plain.sendMessage('Give a synthetic reply')
    if (mode === 'agent') await hook.result.current.agent.sendAgentMessage('Give a synthetic reply')
    if (mode === 'codex') await hook.result.current.codex.sendInstruction('Give a synthetic reply')
  })
  const conversation = useChatStore.getState().conversations.find(c => c.id === id)!
  expect(conversation.messages.some(m => m.role === 'assistant' && m.content.includes('Synthetic visible answer.'))).toBe(true)
  expect(payloads.length).toBeGreaterThan(0)
  expect(payloads.join('\n')).not.toContain('candidate-context-marker')
  expect(payloads.join('\n')).not.toContain('keep it with the memory tool')
  expect(extraction).not.toHaveBeenCalled()
  expect(useMemoryStore.getState().entries).toBe(before)
})
