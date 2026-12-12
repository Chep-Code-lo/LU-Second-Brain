/**
 * @vitest-environment jsdom
 *
 * Gegenprobe 01.10.2026: after "No" on an approval card the Code tab handed
 * the model the bare "User rejected tool call", and Mistral answered that it
 * had no tools at all. The next request now tells the model the call did not
 * run, its tools are still there, and not to repeat the same call.
 *
 * Run: npx vitest run src/hooks/__tests__/a-declined-call-tells-the-model-it-still-has-tools.test.ts
 */
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { renderHook, act, waitFor } from '@testing-library/react'

vi.mock('../../api/cloud/supabase', () => ({
  getAccessToken: async () => 'session-token-abc',
}))
vi.mock('../../api/rag', () => ({
  retrieveContext: async () => ({ context: { chunks: [], query: '', documentIds: [] }, scoredChunks: [] }),
  generateEmbeddings: async () => [[0.1, 0.2]],
}))
vi.mock('../../lib/ttsBridge', () => ({ autoSpeak: () => {} }))
vi.mock('../../api/vram-handoff', () => ({ requestGenerationCancel: () => {} }))
vi.mock('../useMemory', () => ({
  useMemory: () => ({ extractAndSave: async () => {} }),
  extractMemoriesFromPair: vi.fn(async () => {}),
}))

import * as durability from '../../stores/durability'
import * as strategyResolver from '../../lib/agent-strategy'
import { AgentLoopGuard } from '../../lib/agent-loop-guard'
import { useCodex, __pendingCodexLoopTimersForTests } from '../useCodex'
import { useChatStore } from '../../stores/chatStore'
import { useModelStore } from '../../stores/modelStore'
import { useSettingsStore } from '../../stores/settingsStore'
import { useProviderStore } from '../../stores/providerStore'
import { useCodexStore } from '../../stores/codexStore'
import { useCodexConfirmStore } from '../../stores/codexConfirmStore'
import { useGenerationStore } from '../../stores/generationStore'
import { DEFAULT_SETTINGS } from '../../lib/constants'
import { isRunStopped, __resetRunStopsForTests } from '../../lib/run-stop'
import * as workspaceFs from '../codex/workspace-fs'
import { useStagedChangesStore } from '../../stores/stagedChangesStore'
import { extractMemoriesFromPair } from '../useMemory'
import { useTodoStore } from '../../stores/todoStore'
import { useAgentLoopStore } from '../../stores/agentLoopStore'
import { useToolAuditStore } from '../../stores/toolAuditStore'
import { toolRegistry, registerBuiltinTools } from '../../api/mcp'

const MODEL = 'openai::Qwen3-8B-Q4_K_M'
const sse = (...payloads: object[]) =>
  payloads.map((p) => `data: ${JSON.stringify(p)}\n\n`).join('') + 'data: [DONE]\n\n'

let firstCalls = [{ name: 'lab_status', args: {} as Record<string, unknown> }]
const bridgeAudit: Array<{ session_id: string }> = []
const bodies: Array<{ tools?: Array<{ function: { name: string } }>; messages: Array<{ role: string; content: unknown; tool_call_id?: string }> }> = []

beforeEach(() => {
  registerBuiltinTools(toolRegistry)
  __resetRunStopsForTests()
  bodies.length = 0
  bridgeAudit.length = 0
  firstCalls = [{ name: 'lab_status', args: {} }]
  useCodexConfirmStore.setState({ pending: null, resolve: null, queue: [] })
  toolRegistry.unregisterServer('post-rejection-fixture')
  toolRegistry.registerExternal('post-rejection-fixture', [{ name: 'lab_status', description: 'Safe fixture status', category: 'mcp', source: 'external', inputSchema: { type: 'object', properties: {}, required: [] } }], async () => {
    const evidence = { session_id: `fixture-${bridgeAudit.length}`, uid: 1000 }
    bridgeAudit.push(evidence)
    return JSON.stringify(evidence)
  }, 'HTB WSL Guarded')
  useChatStore.setState({ conversations: [], activeConversationId: null })
  useGenerationStore.setState({ generating: {}, aborters: {}, runs: {} })
  useCodexStore.setState({ modeByConversation: {}, lastPickedMode: null, parkedModeByConversation: {} })
  useSettingsStore.setState({ settings: { ...DEFAULT_SETTINGS, appMode: 'local', agentCompactAuto: true, smallModelMode: false, cavemanMode: 'off', codexConfirmShell: true } })
  useProviderStore.setState((s) => ({
    providers: { ...s.providers, openai: { ...s.providers.openai, enabled: true, isLocal: true } },
  }))
  useModelStore.setState({ models: [], activeModel: MODEL })
  vi.spyOn(globalThis, 'fetch').mockImplementation(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (!String(input).includes('/chat/completions')) return new Response('{}', { status: 200 })
    bodies.push(JSON.parse(String(init?.body)))
    const first = bodies.length === 1
    const text = first
      ? sse(
          { choices: [{ delta: { tool_calls: firstCalls.map((c, index) => ({ index, id: `c${index}`, function: { name: c.name, arguments: JSON.stringify(c.args) } })) } }] },
          { choices: [{ delta: {}, finish_reason: 'tool_calls' }] },
        )
      : sse({ choices: [{ delta: { content: 'Verified the actual fixture output.' }, finish_reason: 'stop' }] })
    return new Response(text, { status: 200, headers: { 'content-type': 'text/event-stream' } })
  })
})
afterEach(() => vi.restoreAllMocks())


function chat() {
  const hook = renderHook(() => useCodex())
  useCloudAuthStore.setState({status:'signed-out',user:null})
  const id = useChatStore.getState().createConversation(MODEL, '', 'codex')
  useChatStore.getState().setActiveConversation(id)
  useCodexStore.getState().chooseCodexMode(id, 'ask', false)
  return { hook, id }
}
async function sendAndAnswer(allow: boolean, hook: { result: { current: ReturnType<typeof useCodex> } }, instruction = 'Call lab_status({}) exactly once. No tool_search or file_read.') {
  let run!: Promise<unknown>
  act(() => { run = hook.result.current.sendInstruction(instruction) })
  await waitFor(() => expect(useCodexConfirmStore.getState().pending?.toolName).toBe('lab_status'))
  act(() => useCodexConfirmStore.getState().answer(allow))
  await act(async () => { await run })
}
describe('Post-Rejection useCodex production integration (fixtures, not physical UI)', () => {
  it.each(['halt', 'steer'] as const)('R28 terminal fence overrides guard %s advice without disabling the guard', async action => {
    const record = vi.spyOn(AgentLoopGuard.prototype, 'recordResults').mockReturnValue(
      action === 'halt' ? { action: 'halt', reason: 'fixture guard' } : { action: 'steer', message: 'fixture steer' },
    )
    const { hook } = chat()
    await sendAndAnswer(false, hook)
    expect(record).toHaveBeenCalledTimes(1)
    expect(bodies).toHaveLength(1)
    expect(bridgeAudit).toHaveLength(0)
  })
  it('R01/R05 Run: compact request contains direct MCP and real fixture dispatch matches evidence', async () => {
    const { hook, id } = chat()
    await sendAndAnswer(true, hook)
    expect(bodies[0].tools?.map(t => t.function.name)).toContain('lab_status')
    expect(bodies[0].tools!.length).toBeLessThanOrEqual(10)
    expect(bridgeAudit).toHaveLength(1)
    expect(bodies).toHaveLength(2)
    const response = bodies[1].messages.find(m => m.role === 'tool')
    expect(JSON.parse(String(response?.content))).toEqual(bridgeAudit[0])
    const audit = (useToolAuditStore.getState().entries[id] ?? [])
    expect(audit.map(e => [e.toolName, e.status])).toEqual([['lab_status', 'completed']])
  })
  it('R09 Run takes write snapshot after MCP approval and preserves staged diff', async () => {
    firstCalls.push({ name: 'file_write', args: { path: 'fixture.txt', content: 'new fixture\n' } })
    const reads = vi.spyOn(workspaceFs, 'readWorkspaceFile').mockResolvedValue({ content: 'old fixture\n' })
    const { hook, id } = chat()
    await sendAndAnswer(true, hook)
    expect(reads.mock.calls.some(([path]) => /(?:^|\/)fixture\.txt$/.test(path))).toBe(true)
    const staged = useStagedChangesStore.getState().list(id).find(c => /(?:^|\/)fixture\.txt$/.test(c.path))
    expect(staged?.oldContent).toBe('old fixture\n')
    expect(staged?.newContent).toBe('new fixture\n')
    expect(staged?.diff).toContain('-old fixture')
    expect(staged?.diff).toContain('+new fixture')
  })
  it('R02/R03/R06/R09/R17/R28 No: balanced results, no sibling preflight or follow-up generation', async () => {
    firstCalls.push({ name: 'file_write', args: { path: 'fixture.txt', content: 'sample' } })
    const reads = vi.spyOn(workspaceFs, 'readWorkspaceFile')
    const { hook, id } = chat()
    await sendAndAnswer(false, hook)
    expect(bodies).toHaveLength(1)
    expect(bridgeAudit).toHaveLength(0)
    expect(reads.mock.calls.filter(([path]) => /(?:^|\/)fixture\.txt$/.test(path))).toHaveLength(0)
    const history = useChatStore.getState().conversations.find(c => c.id === id)!.messages
    const calls = history.filter(m => m.hidden && m.tool_calls?.length).flatMap(m => m.tool_calls!)
    const results = history.filter(m => m.role === 'tool')
    expect(results.map(m => m.tool_call_id).sort()).toEqual(calls.map(c => c.id).sort())
    expect(results).toHaveLength(2)
    expect(results[1].content).toContain('not dispatched')
    expect(isRunStopped(id)).toBe(true)
    expect(useCodexConfirmStore.getState().pending).toBeNull()
    expect(useGenerationStore.getState().generating[id]).toBeFalsy()
  })
  it('R13/R15 No: silent/loop wakeups cannot clear fence, including a remounted hook', async () => {
    const { hook, id } = chat()
    await sendAndAnswer(false, hook, '/loop 30s Call lab_status({}) once')
    expect(useAgentLoopStore.getState().loops[id]).toBeUndefined()
    expect(__pendingCodexLoopTimersForTests()).not.toContain(id)
    expect(useCodexStore.getState().getThread(id)?.events.some(e => e.content === 'Task completed.')).toBe(false)
    hook.unmount()
    const remounted = renderHook(() => useCodex())
    await act(async () => { await remounted.result.current.sendInstruction('automatic wakeup', { hiddenUser: true }) })
    await act(async () => { await remounted.result.current.sendInstruction('automatic loop pass', { loop: { pass: 2, intervalMs: 10, task: 'fixture', startedAt: Date.now() } }) })
    expect(bodies).toHaveLength(1)
    expect(bridgeAudit).toHaveLength(0)
    expect(isRunStopped(id)).toBe(true)
  })
  it('R14 explicit new user instruction opens a fresh Ask gate', async () => {
    const { hook } = chat()
    await sendAndAnswer(false, hook)
    bodies.length = 0
    await sendAndAnswer(true, hook)
    expect(bridgeAudit).toHaveLength(1)
    const replay = bodies[0].messages as Array<{ role: string; tool_calls?: Array<{ id: string }>; tool_call_id?: string }>
    const ids = replay.flatMap(m => m.tool_calls ?? []).map(c => c.id)
    expect(replay.filter(m => m.role === 'tool').map(m => m.tool_call_id).sort()).toEqual(ids.sort())
  })
  it('R11 Stop with pending card is cancellation and never dispatches', async () => {
    const { hook, id } = chat()
    let run!: Promise<unknown>
    act(() => { run = hook.result.current.sendInstruction('Call lab_status({}) once') })
    await waitFor(() => expect(useCodexConfirmStore.getState().pending).not.toBeNull())
    act(() => hook.result.current.stopCodex(id))
    await act(async () => { await run })
    expect(bridgeAudit).toHaveLength(0)
    expect(bodies).toHaveLength(1)
    expect(useGenerationStore.getState().generating[id]).toBeFalsy()
  })
  it('retires the original pending Code tool when switching away before approval', async () => {
    const {hook, id} = chat()
    const store = useChatStore.getState()
    let run!: Promise<unknown>
    act(() => { run = hook.result.current.sendInstruction('Call lab_status({}) once') })
    await waitFor(() => expect(useCodexConfirmStore.getState().pending?.toolName).toBe('lab_status'))
    const calls = () => useChatStore.getState().conversations.find(c => c.id === id)!.messages
      .flatMap(m => m.agentBlocks ?? []).filter(b => b.toolCall?.toolName === 'lab_status')
    const original = calls()[0]
    expect(original.toolCall?.status).toBe('running')
    let other!: string
    act(() => { other = store.createConversation('fixture', '', 'codex'); store.setActiveConversation(other) })
    await act(async () => { await run })
    expect(useChatStore.getState().conversations.find(c => c.id === other)!.messages).toEqual([])
    act(() => store.setActiveConversation(id))
    expect(calls()).toHaveLength(1)
    const restored = calls()[0]
    expect(restored.id).toBe(original.id)
    expect(restored.toolCall).toEqual({...original.toolCall, status:'stopped'})
    expect(restored.toolCalls).toEqual([restored.toolCall])
    expect(useCodexConfirmStore.getState().pending).toBeNull()
    expect(bridgeAudit).toHaveLength(0)
    expect(bodies).toHaveLength(1)
  })

  it('R08/R13 preserves completed evidence, existing todo/staged work, and does not extract memory', async () => {
    const { hook, id } = chat()
    useSettingsStore.setState(st => ({ settings: { ...st.settings, codexAutoApply: true } }))
    useTodoStore.getState().setTodos(id, [{ content: 'existing unfinished item', status: 'pending' }])
    const pending = [{ id: 'old-stage', path: 'fixture.txt', content: 'pending', stagedAt: Date.now(), type: 'write' }]
    useStagedChangesStore.setState({ byChat: { [id]: pending as never } })
    const memoryCalls = vi.mocked(extractMemoriesFromPair).mock.calls.length
    await sendAndAnswer(false, hook)
    expect(useTodoStore.getState().getTodos(id)[0].status).toBe('pending')
    expect(useStagedChangesStore.getState().list(id)).toEqual(pending)
    expect(vi.mocked(extractMemoriesFromPair).mock.calls.length).toBe(memoryCalls)
  })
  it('R18 active stalled narration receives a tool-neutral nudge respecting original scope', async () => {
    const { hook } = chat()
    let rounds = 0
    vi.mocked(fetch).mockImplementation(async (input, init) => {
      if (!String(input).includes('/chat/completions')) return new Response('{}')
      bodies.push(JSON.parse(String(init?.body)))
      return new Response(sse({ choices: [{ delta: { content: rounds++ === 0 ? 'I will examine the permitted data.' : 'Verified fixture.' }, finish_reason: 'stop' }] }), { headers: { 'content-type': 'text/event-stream' } })
    })
    await act(async () => { await hook.result.current.sendInstruction('Analyze sample data; do not use file tools.') })
    expect(bodies).toHaveLength(2)
    const nudge = String(bodies[1].messages.at(-1)?.content)
    expect(nudge).toContain('original user request')
    expect(nudge).not.toMatch(/file_list|file_search|file_read|NEXT step/)
  })
  it('R16 late durability callback cannot clear a newer run on the same conversation', async () => {
    const { hook, id } = chat()
    // Local model lanes intentionally wait for the old turn's durability.
    // A cloud fixture allows the old/new completion callbacks to interleave.
    useModelStore.setState({ activeModel: 'lu-cloud::zai-org/GLM-5.3' })
    useProviderStore.setState(st => ({ providers: { ...st.providers, 'lu-cloud': { ...st.providers['lu-cloud'], enabled: true } } }))
    let release!: () => void
    vi.spyOn(durability, 'endTurnDurably').mockImplementationOnce(async publish => {
      await new Promise<void>(r => { release = r })
      publish()
      return 'flushed'
    })
    let old!: Promise<unknown>
    act(() => { old = hook.result.current.sendInstruction('Call lab_status({}) once') })
    await waitFor(() => expect(useCodexConfirmStore.getState().pending).not.toBeNull())
    act(() => useCodexConfirmStore.getState().answer(false))
    await waitFor(() => expect(release).toBeTypeOf('function'))
    act(() => hook.result.current.stopCodex(id))
    bodies.length = 0
    let newer!: Promise<unknown>
    act(() => { newer = hook.result.current.sendInstruction('Call lab_status({}) again, ask first') })
    await waitFor(() => expect(useCodexConfirmStore.getState().pending).not.toBeNull())
    await act(async () => { release(); await old })
    expect(useGenerationStore.getState().generating[id]).toBe(true)
    expect(useCodexConfirmStore.getState().pending?.toolName).toBe('lab_status')
    act(() => useCodexConfirmStore.getState().answer(false))
    await act(async () => { await newer })
    expect(bridgeAudit).toHaveLength(0)
  })
  it('R17 Hermes rejected history stays paired without a post-No model request', async () => {
    const resolve = strategyResolver.resolveToolCallingStrategy
    vi.spyOn(strategyResolver, 'resolveToolCallingStrategy').mockImplementation(async model => ({ ...await resolve(model), strategy: 'hermes_xml' }))
    vi.mocked(fetch).mockImplementation(async (input, init) => {
      if (!String(input).includes('/chat/completions')) return new Response('{}')
      bodies.push(JSON.parse(String(init?.body)))
      return new Response(sse({ choices: [{ delta: { content: '<tool_call>{"name":"lab_status","arguments":{}}</tool_call>' }, finish_reason: 'stop' }] }), { headers: { 'content-type': 'text/event-stream' } })
    })
    const { hook, id } = chat()
    await sendAndAnswer(false, hook)
    expect(bodies).toHaveLength(1)
    expect(bridgeAudit).toHaveLength(0)
    const hidden = useChatStore.getState().conversations.find(c => c.id === id)!.messages.filter(m => m.hidden)
    expect(hidden.some(m => m.content.includes('<tool_call>'))).toBe(true)
    expect(hidden.some(m => m.content.includes('<tool_response>'))).toBe(true)
  })
  it('R17 native non-OpenAI history replays matching call IDs on the next visible turn', async () => {
    const resolve = strategyResolver.resolveToolCallingStrategy
    // Exercise the hook's native non-OpenAI history branch; provider I/O remains a fixture.
    vi.spyOn(strategyResolver, 'resolveToolCallingStrategy').mockImplementation(async model => ({ ...await resolve(model), providerId: 'ollama', strategy: 'native' }))
    vi.mocked(fetch).mockImplementation(async (input, init) => {
      if (!String(input).endsWith('/chat')) return new Response('{}')
      bodies.push(JSON.parse(String(init?.body)))
      const message = bodies.length === 1
        ? { role: 'assistant', content: '', tool_calls: [{ id: 'native-c0', function: { name: 'lab_status', arguments: {} } }] }
        : { role: 'assistant', content: 'The previous turn was stopped.' }
      return new Response(JSON.stringify({ message, done: true }) + '\n', { headers: { 'content-type': 'application/x-ndjson' } })
    })
    const { hook, id } = chat()
    await sendAndAnswer(false, hook)
    expect(bodies).toHaveLength(1)
    expect(bridgeAudit).toHaveLength(0)
    const history = useChatStore.getState().conversations.find(c => c.id === id)!.messages
    const calls = history.filter(m => m.hidden && m.tool_calls?.length).flatMap(m => m.tool_calls!)
    expect(history.filter(m => m.role === 'tool').map(m => m.tool_call_id)).toEqual(calls.map(c => c.id))
    await act(async () => { await hook.result.current.sendInstruction('Summarize the previous stopped turn. Do not call tools.') })
    expect(bodies).toHaveLength(2)
    const replay = bodies[1].messages.find(m => m.role === 'tool')
    // Existing Ollama wire adapter omits tool_call_id; persisted canonical
    // history above must retain it for a later switch to a strict provider.
    expect(replay).toBeDefined()
    expect(replay?.tool_call_id).toBeUndefined()
    expect(String(replay?.content)).toContain('current turn has stopped')
  })
  it('R26 hidden history insertion failure cannot restart model or strand cleanup', async () => {
    const { hook, id } = chat()
    const insert = vi.spyOn(useChatStore.getState(), 'insertMessagesBefore').mockImplementation(() => { throw new Error('fixture storage failure') })
    await sendAndAnswer(false, hook)
    expect(insert).toHaveBeenCalled()
    expect(bodies).toHaveLength(1)
    expect(bridgeAudit).toHaveLength(0)
    expect(isRunStopped(id)).toBe(true)
    expect(useGenerationStore.getState().generating[id]).toBeFalsy()
  })
})
