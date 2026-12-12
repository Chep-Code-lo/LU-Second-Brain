// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { act, renderHook } from '@testing-library/react'
vi.mock('../../lib/ttsBridge',()=>({autoSpeak:()=>{}}))
vi.mock('../useMemory',()=>({useMemory:()=>({extractAndSave:async()=>{}}),extractMemoriesFromPair:async()=>{}}))
vi.mock('../../lib/run-lane-of-model',()=>({laneOf:()=> 'cloud',currentLaneFacts:()=>({openaiSlotIsLocal:false,ollamaBaseIsLocal:true})}))
vi.mock('../../lib/context-compaction',async original=>({...await original<typeof import('../../lib/context-compaction')>(),getChatWindowTokens:async()=>8192}))
import { useChat } from '../useChat'
import { useChatStore } from '../../stores/chatStore'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { useModelStore } from '../../stores/modelStore'
import { useProviderStore } from '../../stores/providerStore'
import { useMemoryStore, __setMemoryEmbedFn } from '../../stores/memoryStore'
import { useMemoryBindings } from '../../lib/memory-policy-session'
import { useSettingsStore } from '../../stores/settingsStore'
import { useGenerationStore } from '../../stores/generationStore'
import { useChatNoticeStore } from '../../stores/chatNoticeStore'
import { useAgentModeStore } from '../../stores/agentModeStore'
import { DEFAULT_SETTINGS } from '../../lib/constants'
import { restrictTranscript, lineageNotice } from '../../lib/transcript-lineage'
import { __resetRunLanesForTests } from '../../lib/run-lanes'
import { __resetRunStopsForTests } from '../../lib/run-stop'

const pixels='iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=='
let posts:string[]
beforeEach(()=>{
  localStorage.clear();posts=[]
  __resetRunLanesForTests();__resetRunStopsForTests()
  useCloudAuthStore.getState().setSignedOut()
  useMemoryBindings.setState({rooms:{}})
  useMemoryStore.setState({entries:[],activeMemoryOwner:null,memoryCollectionRevision:0})
  __setMemoryEmbedFn(async()=>[])
  useChatStore.setState({conversations:[],activeConversationId:null})
  useGenerationStore.setState({generating:{},aborters:{},runs:{}})
  useAgentModeStore.setState({agentModeActive:{}})
  useChatNoticeStore.getState().clear()
  useSettingsStore.setState({settings:{...DEFAULT_SETTINGS,appMode:'local',cavemanMode:'off'},personas:[],activePersonaId:undefined})
  useProviderStore.setState(s=>({providers:{...s.providers,openai:{...s.providers.openai,enabled:true,managed:false,isLocal:false,baseUrl:'https://api.openai.com/v1'}}}))
  vi.stubGlobal('fetch',vi.fn(async(_url:RequestInfo|URL,init?:RequestInit)=>{
    if(init?.method!=='POST')return new Response('{}')
    posts.push(String(init.body))
    return new Response('data: {"choices":[{"delta":{"content":"Synthetic reply"}}]}\n\ndata: [DONE]\n\n')
  }))
})
afterEach(()=>{__setMemoryEmbedFn();vi.restoreAllMocks();vi.unstubAllGlobals()})

function history(model:string,protectedHistory=false){
  useModelStore.setState({models:[],activeModel:model})
  const id=useChatStore.getState().createConversation(model,'')
  useChatStore.getState().addMessage(id,{id:'previous-user',role:'user',content:'Earlier ordinary image [attachment 1]',timestamp:1,
    images:[{name:'synthetic.png',mimeType:'image/png',data:pixels}]})
  useChatStore.getState().addMessage(id,{id:'previous-answer',role:'assistant',content:'Earlier ordinary answer',timestamp:2})
  if(protectedHistory)expect(restrictTranscript(id)).toBe(true)
  return id
}
async function send(){const hook=renderHook(()=>useChat());try{await act(async()=>{await hook.result.current.sendMessage('Continue this ordinary discussion')})}finally{hook.unmount()}}

it('preserves upstream ordinary-history behavior for a model without vision, without resending old image bytes',async()=>{
  history('openai::model-without-vision')
  await send()
  expect(posts).toHaveLength(1)
  expect(posts[0]).toContain('attachment 1')
  expect(posts[0]).not.toContain(pixels)
})
it('preserves upstream ordinary-history behavior for a vision model',async()=>{
  history('openai::llava-v1.6')
  await send()
  expect(posts).toHaveLength(1)
  expect(posts[0]).toContain(pixels)
})
it.each(['openai::model-without-vision','openai::llava-v1.6'])('holds explicitly protected historical pixels and derived text for %s',async model=>{
  history(model,true)
  await send()
  expect(posts).toEqual([])
  expect(useChatNoticeStore.getState().notices.some(n=>n.text===lineageNotice)).toBe(true)
})
