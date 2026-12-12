// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { captureLegacyMemoryAccess } from '../../../lib/legacy-memory-access'
import { useMemoryBindings } from '../../../lib/memory-policy-session'
import { useChatStore } from '../../../stores/chatStore'
import { useCloudAuthStore } from '../../../stores/cloudAuthStore'
import { useMemoryStore } from '../../../stores/memoryStore'
import { useModelStore } from '../../../stores/modelStore'
import { useProviderStore } from '../../../stores/providerStore'
import { useSettingsStore } from '../../../stores/settingsStore'
import { DEFAULT_SETTINGS } from '../../../lib/constants'
import { getProviderForModel } from '../registry'
import { getOllamaBase, setOllamaBase } from '../../backend'
import type { ProviderConfig, ProviderId, ChatStreamChunk } from '../types'
import type { Conversation } from '../../../types/chat'
import { CLOUD_BASE } from '../../cloud/config'

vi.mock('../../cloud/supabase', () => ({ getAccessToken: async () => 'synthetic-test-token' }))
const room = 'legacy-routing-room'
const providerIds = ['openai', 'anthropic', 'ollama', 'lu-cloud'] as const
let oldOllamaBase: string
let posts: string[]
let onPost: (() => void) | undefined
let firstStatus: number | undefined

function config(id: ProviderId): ProviderConfig {
  return {id, name: id, enabled: true, apiKey: 'synthetic', isLocal: id === 'ollama',
    baseUrl: id === 'openai' ? 'https://api.openai.com/v1' : id === 'anthropic' ? 'https://api.anthropic.com/V1'
      : id === 'lu-cloud' ? 'https://untrusted-config.invalid' : 'http://localhost:11434'}
}
function select(id: ProviderId) {
  const model = `${id}::fixture`
  useChatStore.setState({activeConversationId: room, conversations: [{id:room, title:'Synthetic', model,
    messages:[], systemPrompt:'', createdAt:1, updatedAt:1} as Conversation]})
  useModelStore.setState({activeModel:model, models:[]})
  return { model, ...getProviderForModel(model) }
}
async function drain(stream: AsyncGenerator<ChatStreamChunk>) { for await (const _ of stream) { /* consume real provider parsing */ } }

beforeEach(() => {
  localStorage.clear()
  oldOllamaBase = getOllamaBase()
  setOllamaBase('http://localhost:11434')
  posts = []; onPost = undefined; firstStatus = undefined
  useCloudAuthStore.getState().setSignedIn({id:'synthetic-owner'}, {licenseActive:true,tier:null,access:true,quota:null})
  useMemoryStore.setState({activeMemoryOwner:'synthetic-owner', memoryCollectionRevision:0})
  useMemoryBindings.setState({rooms:{}})
  useSettingsStore.setState({settings:{...DEFAULT_SETTINGS}, personas:[], activePersonaId:undefined})
  useProviderStore.setState(s => ({providers:{...s.providers, ...Object.fromEntries(providerIds.map(id => [id, config(id)]))}}))
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input)
    if (init?.method !== 'POST' || !/chat\/completions|messages$|\/chat$/.test(url)) return new Response('{}')
    posts.push(url)
    onPost?.()
    if (firstStatus && posts.length === 1) return new Response('{}', {status:firstStatus})
    if (/\/messages$/.test(url)) return new Response('data: {"type":"message_stop"}\n\n')
    if (/\/chat$/.test(url)) return new Response('{"message":{"content":"ok"},"done":true}\n')
    return new Response('data: {"choices":[{"delta":{"content":"ok"}}]}\n\ndata: [DONE]\n\n')
  }))
})
afterEach(() => { setOllamaBase(oldOllamaBase); vi.restoreAllMocks(); vi.unstubAllGlobals() })

it.each(providerIds)('routes ordinary legacy memory through the real %s provider without a managed-memory grant', async id => {
  const {model, provider, modelId} = select(id)
  const access = captureLegacyMemoryAccess(room, model)!
  try {
    expect(access).not.toBeNull()
    await drain(provider.chatStream(modelId, [{role:'user',content:'Synthetic renderer memory'}], {
      signal:access.signal, legacyMemoryDestinationAllowed:url => access.allow('inject',url),
    }))
    expect(posts).toHaveLength(1)
    const expected = id === 'lu-cloud' ? `${CLOUD_BASE}/api/inference/v1/chat/completions`
      : id === 'ollama' ? '/api/chat' : id === 'anthropic' ? 'https://api.anthropic.com/V1/messages' : 'https://api.openai.com/v1/chat/completions'
    expect(posts[0]).toBe(expected)
  } finally { access.close() }
})

it.each(providerIds)('does not reinterpret an explicit protected %s request as legacy transport', async id => {
  const {provider, modelId} = select(id)
  await expect(drain(provider.chatStream(modelId, [{role:'user',content:'synthetic protected'}], {
    memoryDestinationAllowed:() => true,
  }))).rejects.toThrow(/authorization/i)
  expect(posts).toHaveLength(0)
})

it.each(providerIds)('rejects revoked %s legacy access before any POST', async id => {
  const {model, provider, modelId} = select(id)
  const access = captureLegacyMemoryAccess(room,model)!
  useCloudAuthStore.getState().setSignedOut()
  try {
    await expect(drain(provider.chatStream(modelId, [{role:'user',content:'synthetic'}], {
      legacyMemoryDestinationAllowed:url=>access.allow('inject',url),
    }))).rejects.toThrow(/memory|authorization/i)
    expect(posts).toHaveLength(0)
  } finally { access.close() }
})

it.each(['openai','anthropic','ollama'] as const)('rechecks %s authority before protocol fallback retries', async id => {
  const {model, provider, modelId} = select(id)
  const access = captureLegacyMemoryAccess(room,model)!
  firstStatus = 400
  onPost = () => {useChatStore.setState({activeConversationId:'other'})}
  try {
    await expect(drain(provider.chatStream(modelId, [{role:'user',content:'synthetic'}], {
      thinking:true, legacyMemoryDestinationAllowed:url=>access.allow('inject',url),
    }))).rejects.toThrow()
    expect(posts).toHaveLength(1)
  } finally {access.close()}
})
