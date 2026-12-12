import { afterEach, beforeEach, expect, test, vi } from 'vitest'
vi.hoisted(() => { vi.stubGlobal('__LU_PHASE8B_MANUAL_FIRST__', true) })
import { PHASE8B_MANUAL_FIRST } from '../phase8b-build'
import { captureMemoryAccess, setRoomMemoryMode, useMemoryBindings } from '../memory-policy-session'
import { savePendingMemory } from '../scoped-memory-writes'
import { useMemoryStore, __setMemoryEmbedFn } from '../../stores/memoryStore'
import { useChatStore } from '../../stores/chatStore'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { useModelStore } from '../../stores/modelStore'
import { useProviderStore } from '../../stores/providerStore'
import { extractMemoriesFromPair } from '../../hooks/useMemory'
import { beginAgentRun, endAgentRun } from '../../api/agent-context'
import { bindMemoryRun, runMemoryAccess, scopedToolMemory } from '../scoped-memory-writes'

const model = 'openai::synthetic'
const draft = { type: 'user' as const, title: 'Synthetic secret', description: 'fixture', content: 'candidate-context-marker', tags: [] }
let id: string
beforeEach(() => {
  useCloudAuthStore.setState({ status: 'signed-out', user: null })
  useMemoryStore.setState({ entries: [], activeMemoryOwner: null, memoryCollectionRevision: 0 })
  useMemoryBindings.setState({ rooms: {} })
  useChatStore.setState({ conversations: [], activeConversationId: null })
  useModelStore.setState({ activeModel: model })
  useProviderStore.setState(s => ({ providers: { ...s.providers, openai: { ...s.providers.openai, enabled: true, managed: true, baseUrl: 'http://127.0.0.1:18181/v1' } } }))
  id = useChatStore.getState().createConversation(model, '')
  useChatStore.getState().setActiveConversation(id)
  expect(setRoomMemoryMode(id, false)).toBe(true)
})
afterEach(() => { __setMemoryEmbedFn(); vi.restoreAllMocks() })

test('candidate denies otherwise eligible legacy plain/Agent/Codex memory authority and automatic writes', async () => {
  expect(PHASE8B_MANUAL_FIRST).toBe(true)
  const before = useMemoryStore.getState().entries
  const fetcher = vi.spyOn(globalThis, 'fetch').mockRejectedValue(new Error('forbidden inference'))
  const fakeAccess = { allow: vi.fn(() => true), current: vi.fn(() => true), context: {} } as unknown as NonNullable<ReturnType<typeof captureMemoryAccess>>
  expect(captureMemoryAccess(id, model)).toBeNull()
  for (const mode of ['lu', 'codex'] as const) {
    useChatStore.setState(s => ({ conversations: s.conversations.map(c => ({ ...c, mode })) }))
    const abort = new AbortController()
    const run = beginAgentRun({ conversationId: id })
    run.abortSignal = abort.signal
    bindMemoryRun(run, model)
    expect(runMemoryAccess(run)).toBeNull()
    expect(scopedToolMemory({ action: 'add', ...draft }, run)).toEqual({ text: 'Memory unavailable for this action.' })
    endAgentRun(run)
  }
  expect(savePendingMemory(fakeAccess, draft)).toBe('')
  for (let turn = 0; turn < 4; turn++) await extractMemoriesFromPair('synthetic fact', 'x'.repeat(200), id, { access: fakeAccess })
  expect(fakeAccess.allow).not.toHaveBeenCalled()
  expect(useMemoryStore.getState().entries).toBe(before)
  expect(fetcher).not.toHaveBeenCalled()
})

test('candidate suppresses legacy keyword and semantic context even with a permissive caller predicate', async () => {
  useMemoryStore.setState({ entries: [{ ...draft, id: 'fixture-memory', source: id, createdAt: 1, updatedAt: 1 }] })
  const embed = vi.fn(async () => { throw new Error('forbidden embedding') })
  __setMemoryEmbedFn(embed)
  const store = useMemoryStore.getState(), eligible = vi.fn(() => true)
  expect(store.getMemoriesForPrompt('candidate', 8192, { eligible })).toBe('')
  expect(await store.getMemoriesForPromptAsync('candidate', 8192, { eligible })).toBe('')
  expect(await store.getMemoryContextAsync('candidate', 8192, { eligible })).toEqual({ text: '', memoryIds: [] })
  expect(eligible).not.toHaveBeenCalled()
  expect(embed).not.toHaveBeenCalled()
})
