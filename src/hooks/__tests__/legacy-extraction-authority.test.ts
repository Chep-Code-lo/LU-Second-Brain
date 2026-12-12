// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { extractMemoriesFromPair } from '../useMemory'
import { captureLegacyMemoryAccess } from '../../lib/legacy-memory-access'
import { useMemoryBindings } from '../../lib/memory-policy-session'
import { useChatStore } from '../../stores/chatStore'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { useMemoryStore, __setMemoryEmbedFn } from '../../stores/memoryStore'
import { useModelStore } from '../../stores/modelStore'
import { useProviderStore } from '../../stores/providerStore'
import { useSettingsStore } from '../../stores/settingsStore'
import { DEFAULT_SETTINGS } from '../../lib/constants'
import { plainSelfStatement } from '../../lib/memory-extraction'
import { standOn } from '../../test-support/devices'
import { __resetRunLanesForTests } from '../../lib/run-lanes'
import type { Conversation } from '../../types/chat'

const id = 'legacy-extract-room', model = 'openai::synthetic'
const user = 'I work as a synthetic fixture engineer.'
const answer = 'A synthetic answer. '.repeat(15)
let posts: number
let extracted: string
let beforeReply: (() => Promise<void>) | undefined
beforeEach(() => {
  localStorage.clear()
  standOn('iphone')
  __resetRunLanesForTests()
  posts = 0; extracted = '{"shouldSave":false,"memories":[]}'; beforeReply = undefined
  useCloudAuthStore.getState().setSignedOut()
  useMemoryBindings.setState({rooms:{}})
  useMemoryStore.setState({entries:[], forgotten:[], activeMemoryOwner:null, memoryCollectionRevision:0})
  useMemoryStore.getState().updateMemorySettings({autoExtractEnabled:true,autoExtractInAllModes:true})
  __setMemoryEmbedFn(async () => [])
  useSettingsStore.setState({settings:{...DEFAULT_SETTINGS},personas:[],activePersonaId:undefined})
  useChatStore.setState({activeConversationId:id,conversations:[{id,model,title:'Synthetic',messages:[],systemPrompt:'',createdAt:1,updatedAt:1} as Conversation]})
  useModelStore.setState({activeModel:model,models:[]})
  useProviderStore.setState(s=>({providers:{...s.providers,
    openai:{...s.providers.openai,enabled:true,managed:false,isLocal:false,baseUrl:'https://api.openai.com/v1'},
    anthropic:{...s.providers.anthropic,enabled:false},
  }}))
  vi.stubGlobal('fetch', vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    if(init?.method!=='POST') return new Response('{}')
    posts++
    await beforeReply?.()
    return new Response(`data: ${JSON.stringify({choices:[{delta:{content:extracted}}]})}\n\ndata: [DONE]\n\n`)
  }))
})
afterEach(() => {__setMemoryEmbedFn();vi.restoreAllMocks();vi.unstubAllGlobals()})

it('keeps an ordinary legacy self-statement after a valid empty model result', async () => {
  await extractMemoriesFromPair(user,answer,id,{digest:true})
  expect(posts).toBe(1)
  expect(useMemoryStore.getState().entries.map(e=>e.content)).toEqual([plainSelfStatement(user)!.content])
})

it('asks about three ordinary phone self-statements but keeps the statement only once', async () => {
  for (let i = 0; i < 3; i++) await extractMemoriesFromPair(user, answer, id, { digest: true })
  expect(posts).toBe(3)
  expect(useMemoryStore.getState().entries).toHaveLength(1)
  expect(useMemoryStore.getState().entries[0]).toMatchObject({ type: 'user', content: plainSelfStatement(user)!.content, source: id })
})

it.each(['malformed response', 'transient 503'] as const)('keeps an ordinary phone self-statement after a %s', async failure => {
  if (failure === 'malformed response') extracted = 'Synthetic unreadable extraction response.'
  else vi.stubGlobal('fetch', vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method !== 'POST') return new Response('{}')
    posts++
    return new Response('{"error":{"message":"Synthetic temporary provider failure"}}', { status: 503 })
  }))
  await extractMemoriesFromPair(user, answer, id, { digest: true })
  expect(posts).toBeGreaterThanOrEqual(1)
  expect(useMemoryStore.getState().entries).toHaveLength(1)
  expect(useMemoryStore.getState().entries[0]).toMatchObject({ type: 'user', content: plainSelfStatement(user)!.content, source: id })
})

it('keeps one actual model-produced user fact without adding a second phone fallback', async () => {
  const fact = { type: 'user', title: 'Synthetic occupation', description: 'Synthetic user fact', content: 'The user works as a synthetic fixture engineer.', tags: [] }
  extracted = JSON.stringify({ shouldSave: true, memories: [fact] })
  await extractMemoriesFromPair(user, answer, id, { digest: true })
  expect(posts).toBe(1)
  expect(useMemoryStore.getState().entries).toHaveLength(1)
  expect(useMemoryStore.getState().entries[0]).toMatchObject({ ...fact, source: id })
  expect(useMemoryStore.getState().entries.map(entry => entry.content)).not.toContain(plainSelfStatement(user)!.content)
})

it('an automatic mobile fallback cannot resurrect or lift a forgotten statement tombstone', async () => {
  const statement = plainSelfStatement(user)!
  const key = useMemoryStore.getState().addMemory({...statement,source:id})
  useMemoryStore.getState().removeMemory(key)
  const forgotten = useMemoryStore.getState().forgotten
  expect(forgotten.length).toBeGreaterThan(0)
  await extractMemoriesFromPair(user,answer,id,{digest:true})
  expect(posts).toBe(1)
  expect(useMemoryStore.getState().entries).toEqual([])
  expect(useMemoryStore.getState().forgotten).toEqual(forgotten)
})

it.each([null, undefined])('explicit denied access %s is terminal, with no legacy dispatch or fallback', async access => {
  await extractMemoriesFromPair(user,answer,id,{access,digest:true})
  expect(posts).toBe(0)
  expect(useMemoryStore.getState().entries).toEqual([])
})

it('an explicitly expired access is terminal rather than a request to recapture legacy authority', async () => {
  const access = captureLegacyMemoryAccess(id,model)!
  access.close()
  await extractMemoriesFromPair(user,answer,id,{access,digest:true})
  expect(posts).toBe(0)
  expect(useMemoryStore.getState().entries).toEqual([])
})

it('wrong requested scope does not enter the legacy collection', async () => {
  await extractMemoriesFromPair(user,answer,id,{scope:'foreign-project',digest:true})
  expect(posts).toBe(0)
  expect(useMemoryStore.getState().entries).toEqual([])
})

it.each([401,403])('provider authorization denial %i is terminal, without a mobile fallback write', async status => {
  vi.stubGlobal('fetch', vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    if(init?.method==='POST') posts++
    return new Response('{"error":{"message":"synthetic authorization denied"}}',{status})
  }))
  await extractMemoriesFromPair(user,answer,id,{digest:true})
  expect(posts).toBe(1)
  expect(useMemoryStore.getState().entries).toEqual([])
})

it.each(['cancel','account','project','conversation','route'] as const)('rejects late extraction and fallback after transient %s invalidation', async change => {
  let begin!:()=>void, finish!:()=>void
  const started = new Promise<void>(r=>{begin=r}), release = new Promise<void>(r=>{finish=r})
  beforeReply = async () => {begin();await release}
  extracted = JSON.stringify({shouldSave:true,memories:[{type:'user',title:'Fixture occupation',description:'Synthetic',content:'The user works as a fixture engineer.',tags:[]}]})
  const controller = new AbortController()
  const pending = extractMemoriesFromPair(user,answer,id,{digest:true,signal:controller.signal})
  await started
  if(change==='cancel') controller.abort()
  if(change==='account') {useCloudAuthStore.setState({status:'probing',user:null});useCloudAuthStore.getState().setSignedOut()}
  if(change==='project') {
    useChatStore.setState(s=>({conversations:s.conversations.map(c=>({...c,memoryScope:'other'}))}))
    useChatStore.setState(s=>({conversations:s.conversations.map(c=>({...c,memoryScope:undefined}))}))
  }
  if(change==='conversation') {useChatStore.setState({activeConversationId:'other'});useChatStore.setState({activeConversationId:id})}
  if(change==='route') {
    const provider = useProviderStore.getState().providers.openai
    useProviderStore.setState(s=>({providers:{...s.providers,openai:{...provider,baseUrl:'https://wrong.invalid/v1'}}}))
    useProviderStore.setState(s=>({providers:{...s.providers,openai:provider}}))
  }
  finish(); await pending
  expect(posts).toBe(1)
  expect(useMemoryStore.getState().entries).toEqual([])
})
