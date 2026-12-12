// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { captureWorkflowMemory, saveWorkflowMemory } from '../scoped-memory-writes'
import { setRoomMemoryMode, useMemoryBindings } from '../memory-policy-session'
import { useChatStore } from '../../stores/chatStore'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { useMemoryStore, __setMemoryEmbedFn } from '../../stores/memoryStore'
import { useModelStore } from '../../stores/modelStore'
import { useProviderStore } from '../../stores/providerStore'
import { useSettingsStore } from '../../stores/settingsStore'
import { DEFAULT_SETTINGS } from '../constants'
import { restrictTranscript } from '../transcript-lineage'
import type { Conversation } from '../../types/chat'

const room='synthetic-workflow-room'
const draft={type:'reference' as const,title:'Synthetic workflow result',description:'',content:'Synthetic amber workflow preference',tags:['workflow']}
const changeRoom=(patch:Partial<Conversation>)=>useChatStore.setState(s=>({conversations:s.conversations.map(c=>({...c,...patch}))}))
beforeEach(()=>{
  localStorage.clear()
  useCloudAuthStore.getState().setSignedOut()
  useMemoryStore.setState({entries:[],forgotten:[],activeMemoryOwner:null,memoryCollectionRevision:0})
  useMemoryBindings.setState({rooms:{}})
  useSettingsStore.setState({settings:{...DEFAULT_SETTINGS},personas:[],activePersonaId:undefined})
  useChatStore.setState({activeConversationId:room,conversations:[{id:room,title:'Workflow',model:'ollama::fixture',memoryScope:'A',
    systemPrompt:'',messages:[],createdAt:1,updatedAt:1}]})
  useModelStore.setState({activeModel:null})
  __setMemoryEmbedFn(async()=>[])
})
afterEach(()=>{vi.restoreAllMocks();__setMemoryEmbedFn()})

it('saves an explicit ordinary workflow result into its current renderer project without a model or native grant',()=>{
  const access=captureWorkflowMemory(room,new AbortController().signal)
  expect(access?.current()).toBe(true)
  try {
    const saved=saveWorkflowMemory(access,draft)
    expect(saved.id).toBeTruthy()
    expect(saved.pendingReview).toBe(false)
    expect(useMemoryStore.getState().entries).toEqual([expect.objectContaining({...draft,scope:'A',source:room})])
    expect(useMemoryStore.getState().entries[0].tags).not.toContain('needs-review')
  } finally {access?.close()}
})

it.each(['wrong-owner','inactive','private','group','remote','protected','cancelled','invalid-binding','null-binding'] as const)('denies %s without selecting another collection',kind=>{
  const cancel=new AbortController()
  if(kind==='wrong-owner') useMemoryStore.setState({activeMemoryOwner:'foreign'})
  if(kind==='inactive') useChatStore.setState({activeConversationId:'another'})
  if(kind==='private') changeRoom({memoryOff:true})
  if(kind==='group') changeRoom({groupModels:['a','b']})
  if(kind==='remote') changeRoom({remoteShared:true})
  if(kind==='protected') restrictTranscript(room)
  if(kind==='cancelled') cancel.abort()
  if(kind==='invalid-binding') useMemoryBindings.setState({rooms:{[room]:undefined as never}})
  if(kind==='null-binding') useMemoryBindings.setState({rooms:{[room]:null as never}})
  const add=vi.spyOn(useMemoryStore.getState(),'addMemory')
  const access=captureWorkflowMemory(room,cancel.signal)
  expect(access).toBeNull()
  expect(saveWorkflowMemory(access,draft).id).toBe('')
  expect(add).not.toHaveBeenCalled()
})

it.each(['owner','project','conversation','private','cancel'] as const)('rejects a late write after transient %s invalidation',kind=>{
  const cancel=new AbortController()
  const access=captureWorkflowMemory(room,cancel.signal)!
  expect(access.current()).toBe(true)
  if(kind==='owner') {useCloudAuthStore.setState({status:'probing',user:null});useCloudAuthStore.getState().setSignedOut()}
  if(kind==='project') {changeRoom({memoryScope:'B'});changeRoom({memoryScope:'A'})}
  if(kind==='conversation') {useChatStore.setState({activeConversationId:'other'});useChatStore.setState({activeConversationId:room})}
  if(kind==='private') {changeRoom({memoryOff:true});changeRoom({memoryOff:false})}
  if(kind==='cancel') cancel.abort()
  try {
    expect(saveWorkflowMemory(access,draft).id).toBe('')
    expect(access.current()).toBe(false)
    expect(useMemoryStore.getState().entries).toEqual([])
  } finally {access.close()}
})

it('never resurrects a forgotten ordinary renderer record through an automatic workflow write',()=>{
  const access=captureWorkflowMemory(room,new AbortController().signal)!
  try {
    const first=saveWorkflowMemory(access,draft)
    expect(first.id).toBeTruthy()
    useMemoryStore.getState().removeMemory(first.id)
    expect(saveWorkflowMemory(access,draft).id).toBe('')
    expect(useMemoryStore.getState().entries).toEqual([])
  } finally {access.close()}
})

it('keeps the managed scoped branch pending review and never falls back from a private managed binding',()=>{
  const model='openai::fixture'
  useModelStore.setState({activeModel:model})
  useProviderStore.setState(s=>({providers:{...s.providers,openai:{...s.providers.openai,enabled:true,managed:true,baseUrl:'http://127.0.0.1:12731/v1'}}}))
  expect(setRoomMemoryMode(room,false)).toBe(true)
  const access=captureWorkflowMemory(room,new AbortController().signal)!
  try {
    const saved=saveWorkflowMemory(access,draft)
    expect(saved.id).toBeTruthy()
    expect(saved.pendingReview).toBe(true)
    expect(useMemoryStore.getState().entries[0].tags).toContain('needs-review')
    expect(useMemoryStore.getState().entries[0].scope).toBe('A')
  } finally {access.close()}
  expect(setRoomMemoryMode(room,true)).toBe(true)
  expect(captureWorkflowMemory(room,new AbortController().signal)).toBeNull()
})
