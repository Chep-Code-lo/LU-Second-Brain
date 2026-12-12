/**
 * @vitest-environment jsdom
 *
 * Integration coverage for Agent Chat's actual MCP/tool execution path. The
 * provider, MCP server and approval choice are controlled test fixtures; the
 * hook, approval queue, tool executor and stores are real.
 */
import { act, renderHook, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('../../api/cloud/supabase', () => ({ getAccessToken: async () => null }))
vi.mock('../../api/rag', () => ({
  retrieveContext: async () => ({ context: { chunks: [], query: '', documentIds: [] }, scoredChunks: [] }),
  generateEmbeddings: async () => [[0.1, 0.2]],
}))
vi.mock('../../lib/ttsBridge', () => ({ autoSpeak: () => {} }))
vi.mock('../../api/vram-handoff', () => ({ requestGenerationCancel: () => {} }))
vi.mock('../useMemory', () => ({ extractMemoriesFromPair: vi.fn(async () => {}) }))

import { useAgentChat } from '../useAgentChat'
import { toolRegistry, registerBuiltinTools } from '../../api/mcp'
import { headApproval, listApprovals } from '../../lib/approval-queue'
import { DEFAULT_SETTINGS } from '../../lib/constants'
import { isRunStopped, __resetRunStopsForTests } from '../../lib/run-stop'
import { useAgentModeStore } from '../../stores/agentModeStore'
import { useChatStore } from '../../stores/chatStore'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { useGenerationStore } from '../../stores/generationStore'
import { useModelStore } from '../../stores/modelStore'
import { usePermissionStore } from '../../stores/permissionStore'
import { useProviderStore } from '../../stores/providerStore'
import { useSettingsStore } from '../../stores/settingsStore'

const MODEL = 'openai::Qwen3-8B-Q4_K_M'
const SERVER = 'phase8c-post-rejection-fixture'
const TOOL = 'phase8c_status'
const SECOND_TOOL = 'phase8c_status_second'
const sse = (...payloads: object[]) =>
  payloads.map(payload => `data: ${JSON.stringify(payload)}\n\n`).join('') + 'data: [DONE]\n\n'

function toolTurn(names = [TOOL]) {
  return new Response(sse(
    { choices: [{ delta: { tool_calls: names.map((name, index) => ({ index, id: `call-${index}`, type: 'function', function: { name, arguments: '{}' } })) } }] },
    { choices: [{ delta: {}, finish_reason: 'tool_calls' }] },
  ), { headers: { 'content-type': 'text/event-stream' } })
}

function finalTurn(text = 'Synthetic fixture response.') {
  return new Response(sse({ choices: [{ delta: { content: text }, finish_reason: 'stop' }] }), {
    headers: { 'content-type': 'text/event-stream' },
  })
}

let posts = 0
let calls: string[]
let requestedNames: string[]
let delayedResult: Promise<string> | undefined
let hook: ReturnType<typeof renderHook<ReturnType<typeof useAgentChat>, unknown>>

function seed() {
  const id = useChatStore.getState().createConversation(MODEL, '', 'lu')
  useChatStore.getState().setActiveConversation(id)
  useAgentModeStore.getState().setAgentModeActive(id, true)
  return id
}

beforeEach(() => {
  posts = 0
  calls = []
  delayedResult = undefined
  requestedNames = [TOOL]
  registerBuiltinTools(toolRegistry)
  toolRegistry.unregisterServer(SERVER)
  toolRegistry.registerExternal(SERVER, [TOOL, SECOND_TOOL].map(name => ({
    name,
    description: 'Synthetic status fixture',
    category: 'mcp' as const,
    source: 'external' as const,
    inputSchema: { type: 'object', properties: {}, required: [] },
  })), async (name: string, _args: Record<string, unknown>) => {
    calls.push(name)
    return delayedResult ?? `fixture:${name}`
  }, 'Phase 8C test fixture')
  useCloudAuthStore.setState({ status: 'signed-out', user: null })
  useChatStore.setState({ conversations: [], activeConversationId: null })
  useGenerationStore.setState({ generating: {}, aborters: {}, runs: {} })
  useAgentModeStore.setState({ agentModeActive: {}, workspaces: {}, workspaceSlugs: {}, lastFolder: undefined, sandboxLevel: 'restricted', tutorialCompleted: false, newChatHintDismissed: false })
  useSettingsStore.setState({ settings: { ...DEFAULT_SETTINGS, appMode: 'local', cavemanMode: 'off', smallModelMode: false } })
  useProviderStore.setState(state => ({ providers: { ...state.providers, openai: { ...state.providers.openai, enabled: true, isLocal: true } } }))
  useModelStore.setState({ models: [], activeModel: MODEL })
  usePermissionStore.getState().resetToDefaults()
  usePermissionStore.getState().setGlobalPermission('mcp', 'confirm')
  __resetRunStopsForTests()
  vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
    if (!String(input).includes('/chat/completions')) return new Response('{}')
    posts++
    return posts === 1 ? toolTurn(requestedNames) : finalTurn()
  })
  hook = renderHook(() => useAgentChat()) as typeof hook
})

afterEach(() => {
  hook?.unmount()
  toolRegistry.unregisterServer(SERVER)
  vi.restoreAllMocks()
})

async function send(text = 'Check synthetic status') {
  const run = hook.result.current.sendAgentMessage(text)
  return run
}

describe('useAgentChat Post-Rejection execution integration', () => {
  it('Reject ends the current turn at the executor boundary and a new user turn can start', async () => {
    const id = seed()
    let run!: Promise<void>
    await act(async () => {
      run = send()
      await waitFor(() => expect(headApproval(id)?.toolName).toBe(TOOL))
    })
    expect(posts).toBe(1)
    expect(calls).toEqual([])

    act(() => hook.result.current.rejectToolCall())
    await act(async () => { await run })

    expect(calls).toEqual([])
    expect(posts).toBe(1)
    expect(listApprovals(id)).toEqual([])
    expect(isRunStopped(id)).toBe(true)
    expect(useGenerationStore.getState().generating[id] ?? false).toBe(false)

    // A deliberate new user turn clears the run-local stop and may make its
    // own model request; the rejected turn itself is never resumed.
    await act(async () => { await hook.result.current.sendAgentMessage('Fresh explicit user turn') })
    expect(posts).toBe(2)
  })

  it('Run executes one approved MCP call and permits its ordinary continuation', async () => {
    const id = seed()
    let run!: Promise<void>
    await act(async () => {
      run = send()
      await waitFor(() => expect(headApproval(id)?.toolName).toBe(TOOL))
    })
    act(() => hook.result.current.approveToolCall())
    await act(async () => { await run })
    expect(calls).toEqual([TOOL])
    expect(posts).toBe(2)
    expect(listApprovals(id)).toEqual([])
  })

  it('Reject in a multi-tool batch blocks later calls and leaves no second approval pending', async () => {
    requestedNames = [TOOL, SECOND_TOOL]
    const id = seed()
    let run!: Promise<void>
    await act(async () => {
      run = send()
      await waitFor(() => expect(headApproval(id)?.toolName).toBe(TOOL))
    })
    act(() => hook.result.current.rejectToolCall())
    await new Promise(resolve => setTimeout(resolve, 0))
    const approvalsAfterNo = listApprovals(id)
    // Drain any unexpected sibling card so the pre-fix implementation can
    // fail this assertion cleanly rather than leaving a hanging test run.
    while (headApproval(id)) act(() => hook.result.current.rejectToolCall())
    await act(async () => { await run })
    expect(calls).toEqual([])
    expect(approvalsAfterNo).toEqual([])
    expect(posts).toBe(1)
    expect(listApprovals(id)).toEqual([])
  })

  it('Stop while an approval card is pending cancels the request without dispatch', async () => {
    const id = seed()
    let run!: Promise<void>
    await act(async () => {
      run = send()
      await waitFor(() => expect(headApproval(id)?.toolName).toBe(TOOL))
    })
    act(() => hook.result.current.stopAgent(id))
    await act(async () => { await run })
    expect(posts).toBe(1)
    expect(calls).toEqual([])
    expect(listApprovals(id)).toEqual([])
  })

  it('conversation switch A-B-A revokes a pending approval instead of reviving it', async () => {
    const idA = seed()
    let run!: Promise<void>
    await act(async () => {
      run = send()
      await waitFor(() => expect(headApproval(idA)?.toolName).toBe(TOOL))
    })
    const idB = useChatStore.getState().createConversation(MODEL, '', 'lu')
    act(() => useChatStore.getState().setActiveConversation(idB))
    act(() => useChatStore.getState().setActiveConversation(idA))
    await act(async () => { await run })
    expect(posts).toBe(1)
    expect(calls).toEqual([])
    expect(listApprovals(idA)).toEqual([])
  })

  it('retires the approved tool card after a switch and discards its late result', async () => {
    const room = seed()
    let finish!: (value: string) => void
    delayedResult = new Promise(resolve => { finish = resolve })
    let run!: Promise<void>
    await act(async () => {
      run = send()
      await waitFor(() => expect(headApproval(room)?.toolName).toBe(TOOL))
    })
    act(() => hook.result.current.approveToolCall())
    await waitFor(() => expect(calls).toEqual([TOOL]))
    const card = () => useChatStore.getState().conversations.find(c => c.id === room)
      ?.messages.flatMap(message => message.agentBlocks ?? []).find(block => block.toolCall?.toolName === TOOL)
    expect(card()?.toolCall?.status).toBe('running')
    const other = useChatStore.getState().createConversation(MODEL, '', 'lu')
    act(() => useChatStore.getState().setActiveConversation(other))
    finish('discarded fixture result')
    await act(async () => { await run })
    expect(card()?.toolCall?.status).toBe('stopped')
    expect(card()?.toolCall?.result).toBeUndefined()
    expect(listApprovals(room)).toEqual([])
    expect(useGenerationStore.getState().generating[room] ?? false).toBe(false)
    expect(posts).toBe(1)
    act(() => useChatStore.getState().setActiveConversation(room))
    await act(async () => { await send('Fresh explicit user turn') })
    expect(posts).toBe(2)
    expect(calls).toEqual([TOOL])
    expect(card()?.toolCall?.status).toBe('stopped')
    expect(useChatStore.getState().conversations.find(c => c.id === room)?.messages.at(-1)?.content)
      .toContain('Synthetic fixture response.')
  })

  it('account change revokes a pending approval before dispatch', async () => {
    const id = seed()
    let run!: Promise<void>
    await act(async () => {
      run = send()
      await waitFor(() => expect(headApproval(id)?.toolName).toBe(TOOL))
    })
    act(() => useCloudAuthStore.setState({ status: 'signed-in', user: { id: 'different-synthetic-owner' } }))
    await act(async () => { await run })
    expect(posts).toBe(1)
    expect(calls).toEqual([])
    expect(listApprovals(id)).toEqual([])
  })
})
