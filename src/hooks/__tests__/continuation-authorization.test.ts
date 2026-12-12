// @vitest-environment jsdom
import { act, renderHook, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { useAgentChat } from '../useAgentChat'
import { useCodex } from '../useCodex'
import { useChatStore } from '../../stores/chatStore'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { useCodexStore } from '../../stores/codexStore'
import { useCodexConfirmStore } from '../../stores/codexConfirmStore'
import { useSettingsStore } from '../../stores/settingsStore'
import { useModelStore } from '../../stores/modelStore'
import { useGenerationStore } from '../../stores/generationStore'
import { useProviderStore } from '../../stores/providerStore'
import { useMemoryStore } from '../../stores/memoryStore'
import { setRoomMemoryMode } from '../../lib/memory-policy-session'
import { captureContinuation } from '../../lib/continuation-authorization'
import { usePermissionStore } from '../../stores/permissionStore'
import * as strategy from '../../lib/agent-strategy'
import { restrictTranscript } from '../../lib/transcript-lineage'
import { DEFAULT_SETTINGS } from '../../lib/constants'
import { toolRegistry } from '../../api/mcp'

vi.mock('../../api/cloud/supabase', () => ({ getAccessToken: async () => null }))
vi.mock('../../lib/ttsBridge', () => ({ autoSpeak: () => {} }))
vi.mock('../../api/vram-handoff', () => ({ requestGenerationCancel: () => {} }))
vi.mock('../useMemory', () => ({ extractMemoriesFromPair: vi.fn(async () => {}) }))
const model = 'openai::Qwen3-8B-Q4_K_M'
function latch() {
  let release!: () => void
  const wait = new Promise<void>(resolve => { release = resolve })
  return { wait, release }
}
function reply(tool = false) {
  const delta = tool ? {tool_calls:[{index:0,id:'fixture-call',function:{name:'fixture_status',arguments:'{}'}}]} : {content:'Synthetic response.'}
  const data = {choices:[{delta,finish_reason:tool ? 'tool_calls' : 'stop'}]}
  return new Response('data: ' + JSON.stringify(data) + '\n\ndata: [DONE]\n\n',{headers:{'content-type':'text/event-stream'}})
}
beforeEach(() => {
  useCloudAuthStore.setState({status:'signed-in',user:{id:'fixture-owner'}})
  useMemoryStore.setState(state => ({activeMemoryOwner:'fixture-owner',
    settings:{...state.settings,injectEnabled:true},pinnedMemoryIds:[]}))
  useModelStore.setState({activeModel:model,models:[]})
  useChatStore.setState({conversations:[],activeConversationId:null})
  useGenerationStore.setState({generating:{},aborters:{},runs:{}})
  useSettingsStore.setState({settings:{...DEFAULT_SETTINGS,appMode:'local',memoryCloudOptIn:true}})
  useProviderStore.setState(s => ({providers:{...s.providers, openai:{...s.providers.openai,enabled:true,isLocal:true}}}))
  useCodexConfirmStore.setState({pending:null,resolve:null,queue:[]})
})
afterEach(() => { toolRegistry.unregisterServer('continuation-fixture'); vi.restoreAllMocks() })
function start(surface: 'agent' | 'codex') {
  const id = useChatStore.getState().createConversation(model,'',surface === 'agent' ? 'lu' : 'codex')
  useChatStore.getState().setActiveConversation(id)
  useCodexStore.getState().chooseCodexMode(id,'ask',false)
  const { result } = renderHook(() => ({agent:useAgentChat(),codex:useCodex()}))
  let done!: Promise<unknown>
  act(() => { done = surface === 'agent' ? result.current.agent.sendAgentMessage('Report fixture status') : result.current.codex.sendInstruction('Report fixture status') })
  return { id, done }
}
function mutate(kind: string, id: string) {
  switch (kind) {
    case 'logout': useCloudAuthStore.setState({status:'signed-out',user:null}); break
    case 'owner': useCloudAuthStore.setState({user:{id:'other-owner'}}); break
    case 'provider': useModelStore.setState({activeModel:'another-model'}); break
    case 'destination': useProviderStore.setState(s => ({providers:{...s.providers,openai:{...s.providers.openai,baseUrl:'http://127.0.0.1:3333/v1'}}})); break
    case 'project': useChatStore.setState(s => ({conversations:s.conversations.map(c => c.id === id ? {...c,memoryScope:'project:other'} : c)})); break
    case 'memory off': useChatStore.getState().setConversationMemoryOff(id,true); break
    case 'memory settings': useMemoryStore.getState().updateMemorySettings({injectEnabled:false}); break
    case 'memory pins': useMemoryStore.setState({pinnedMemoryIds:['synthetic-new-selection']}); break
    case 'persona': useChatStore.setState(s => ({conversations:s.conversations.map(c => c.id === id ? {...c,personaEnabled:true,personaId:'fixture-persona'} : c)})); break
    case 'private': expect(setRoomMemoryMode(id,true)).toBe(true); break
    case 'consent': useSettingsStore.setState(s => ({settings:{...s.settings,memoryCloudOptIn:false}})); break
    case 'tool route': toolRegistry.unregisterServer('continuation-fixture'); break
    case 'room': useChatStore.setState({activeConversationId:null}); break
    default: throw new Error('unknown fixture change')
  }
}
describe.each(['agent','codex'] as const)('%s continuation transport', surface => {
  it.each(['owner','provider','destination','project','persona','private','consent','logout','room','tool route','memory off','memory settings','memory pins'])('discards a delayed provider result after %s change',async kind => {
    const gate = latch()
    const requests: string[] = []
    vi.spyOn(globalThis,'fetch').mockImplementation(async (input) => {
      if (!String(input).includes('/chat/completions')) return new Response('{}')
      requests.push(String(input))
      await gate.wait
      return reply(true)
    })
    const tool = vi.fn(async () => 'synthetic')
    toolRegistry.registerExternal('continuation-fixture',[{name:'fixture_status',description:'Synthetic status',category:'mcp',source:'external',inputSchema:{type:'object',properties:{},required:[]}}],tool)
    const { id, done } = start(surface)
    try {
      await waitFor(() => expect(requests).toHaveLength(1))
      act(() => mutate(kind,id))
    } finally { gate.release(); await act(async () => { await done }) }
    expect(requests).toHaveLength(1)
    expect(tool).not.toHaveBeenCalled()
    expect(useCodexConfirmStore.getState().pending).toBeNull()
  })
  it.each([true,false])('checks a pending tool result, revoke=%s', async revoke => {
    const gate = latch()
    const tool = vi.fn(async () => { await gate.wait; return 'synthetic tool evidence' })
    toolRegistry.registerExternal('continuation-fixture',[{name:'fixture_status',description:'Synthetic status',category:'mcp',source:'external',inputSchema:{type:'object',properties:{},required:[]}}],tool)
    if (surface === 'agent') usePermissionStore.getState().setToolOverride('fixture_status','auto')
    const bodies: string[] = []
    vi.spyOn(globalThis,'fetch').mockImplementation(async (input,init) => {
      if (!String(input).includes('/chat/completions')) return new Response('{}')
      bodies.push(String(init?.body))
      return reply(bodies.length === 1)
    })
    const {id,done} = start(surface)
    try {
      if (surface === 'codex') {
        await waitFor(() => expect(useCodexConfirmStore.getState().pending?.toolName).toBe('fixture_status'))
        act(() => useCodexConfirmStore.getState().answer(true))
      }
      await waitFor(() => expect(tool).toHaveBeenCalledOnce())
      if (revoke) act(() => mutate('owner',id))
    } finally {
      gate.release()
      if (useCodexConfirmStore.getState().pending) act(() => useCodexConfirmStore.getState().answer(false))
      await act(async () => { await done })
      usePermissionStore.getState().clearToolOverride('fixture_status')
    }
    expect(bodies).toHaveLength(revoke ? 1 : 2)
    expect(bodies.join(' ').includes('synthetic tool evidence')).toBe(!revoke)
  })
  it('blocks retry after destination change', async () => {
    const gate = latch(), posts: string[] = []
    vi.spyOn(globalThis,'fetch').mockImplementation(async input => {
      if (!String(input).includes('/chat/completions')) return new Response('{}')
      posts.push(String(input))
      await gate.wait
      return new Response('{}',{status:503})
    })
    const {id,done} = start(surface)
    try {
      await waitFor(() => expect(posts).toHaveLength(1))
      act(() => mutate('destination',id))
    } finally { gate.release(); await act(async () => { await done }) }
    expect(posts).toHaveLength(1)
  })
  it('refuses newly restricted history after an asynchronous setup boundary', async () => {
    const gate = latch(), resolving = latch(), posts: string[] = []
    const original = strategy.resolveToolCallingStrategy
    vi.spyOn(strategy,'resolveToolCallingStrategy').mockImplementation(async (...args) => {
      resolving.release()
      await gate.wait
      return original(...args)
    })
    vi.spyOn(globalThis,'fetch').mockImplementation(async input => {
      if (String(input).includes('/chat/completions')) posts.push(String(input))
      return reply()
    })
    const {id,done} = start(surface)
    await resolving.wait
    expect(restrictTranscript(id)).toBe(true)
    gate.release()
    await act(async () => { await done })
    expect(posts).toHaveLength(0)
  })
  it.each(['memory off','memory settings','memory pins','report only'])(
    'rechecks memory policy before the first request after awaited setup: %s', async kind => {
      const gate = latch(), entered = latch(), posts: string[] = []
      const original = strategy.resolveToolCallingStrategy
      vi.spyOn(strategy,'resolveToolCallingStrategy').mockImplementation(async (...args) => {
        entered.release()
        await gate.wait
        return original(...args)
      })
      vi.spyOn(globalThis,'fetch').mockImplementation(async input => {
        if (String(input).includes('/chat/completions')) posts.push(String(input))
        return reply()
      })
      const {id,done} = start(surface)
      try {
        await entered.wait
        act(() => {
          if (kind === 'report only') useMemoryStore.setState({lastSynced:Date.now()})
          else mutate(kind,id)
        })
      } finally { gate.release(); await act(async () => { await done }) }
      expect(posts).toHaveLength(kind === 'report only' ? 1 : 0)
      const history = useChatStore.getState().conversations.find(c => c.id === id)!.messages
      expect(history.some(m => m.role === 'assistant' && m.content.includes('Synthetic response.'))).toBe(kind === 'report only')
    },
  )
  it('allows a new room to finish while the prior room has a delayed response', async () => {
    const old = latch(), entered = latch()
    const posts: string[] = []
    vi.spyOn(globalThis,'fetch').mockImplementation(async (url,init) => {
      if (!String(url).includes('/chat/completions')) return new Response('{}')
      posts.push(String(init?.body))
      if (posts.length === 1) {
        entered.release()
        await old.wait
        return reply(true)
      }
      return reply()
    })
    const first = start(surface)
    await entered.wait
    const second = start(surface)
    old.release()
    await act(async () => { await Promise.all([first.done,second.done]) })
    expect(posts).toHaveLength(2)
    expect(posts[1]).not.toContain('fixture-call')
    const rooms = useChatStore.getState().conversations
    expect(rooms.find(c => c.id === second.id)!.messages.some(m => m.content.includes('Synthetic response.'))).toBe(true)
    expect(rooms.find(c => c.id === first.id)!.messages.some(m => m.content.includes('Synthetic response.'))).toBe(false)
  })
  it('delivers an authorized reply', async () => {
    vi.spyOn(globalThis,'fetch').mockImplementation(async input => String(input).includes('/chat/completions') ? reply() : new Response('{}'))
    const {id,done} = start(surface)
    await act(async () => { await done })
    const history = useChatStore.getState().conversations.find(c => c.id === id)!.messages
    expect(history.some(m => m.role === 'assistant' && m.content.includes('Synthetic response.'))).toBe(true)
  })
})
it('keeps independent leases and permanently revokes a pending operation across an owner round trip', async () => {
  const id = useChatStore.getState().createConversation(model,'','lu')
  useChatStore.getState().setActiveConversation(id)
  const first = captureContinuation(id), second = captureContinuation(id)
  first.close()
  expect(second.current()).toBe(true)
  const gate = latch()
  const pending = second.dispatch(() => gate.wait)
  mutate('owner',id)
  useCloudAuthStore.setState({user:{id:'fixture-owner'}})
  gate.release()
  await expect(pending).rejects.toMatchObject({name:'AbortError'})
  expect(second.controller.signal.aborted).toBe(true)
  second.close()
})

it.each(['memory off','memory settings'])(
  'a %s round trip cannot revive a pending continuation', async kind => {
    const id = useChatStore.getState().createConversation(model,'','lu')
    useChatStore.getState().setActiveConversation(id)
    const grant = captureContinuation(id), gate = latch()
    const pending = grant.dispatch(() => gate.wait)
    mutate(kind,id)
    if (kind === 'memory off') useChatStore.getState().setConversationMemoryOff(id,false)
    else useMemoryStore.getState().updateMemorySettings({injectEnabled:true})
    gate.release()
    await expect(pending).rejects.toMatchObject({name:'AbortError'})
    expect(grant.current()).toBe(false)
    expect(grant.controller.signal.aborted).toBe(true)
    grant.close()
  },
)

it('ignores revoked detached results even if delivery was already queued', async () => {
  const {detachToolCall,runMessageStarted,runMessageEnded} = await import('../../stores/backgroundJobStore')
  const id = useChatStore.getState().createConversation(model,'','lu')
  useChatStore.getState().setActiveConversation(id)
  const grant = captureContinuation(id), stop = vi.fn()
  runMessageStarted('fixture-message')
  detachToolCall({jobId:'job',toolCallId:'call',toolName:'image_generate',convId:id,messageId:'fixture-message',
    startedAt:1,work:Promise.resolve('synthetic private result'),stop,authorization:grant})
  await new Promise(resolve => setTimeout(resolve,0))
  mutate('owner',id)
  runMessageEnded('fixture-message')
  expect(stop).toHaveBeenCalledOnce()
  expect(useChatStore.getState().conversations.find(c => c.id===id)!.messages).toHaveLength(0)
})

it('requires an independent grant for detached delegation before booking a runner', async () => {
  const {buildDelegateExecutor} = await import('../../api/agents/sub-agent')
  const {beginAgentRun,endAgentRun} = await import('../../api/agent-context')
  const id = useChatStore.getState().createConversation(model,'','lu')
  useChatStore.getState().setActiveConversation(id)
  const grant = captureContinuation(id)
  const run = beginAgentRun({conversationId:id})
  run.continuation = {model,check:grant.check}
  const runner = vi.fn(async () => 'fixture result')
  try {
    const message = await buildDelegateExecutor(runner)({goal:'fixture status',background:true},run)
    expect(message).toContain('independent session grant')
    expect(runner).not.toHaveBeenCalled()
  } finally { endAgentRun(run); grant.close() }
})
