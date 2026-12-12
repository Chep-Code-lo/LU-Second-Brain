// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { exportSettingsMemory, settingsMemoryTransferChoice, setRoomMemoryMode, useMemoryBindings } from '../memory-policy-session'
import { useChatStore } from '../../stores/chatStore'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { useMemoryStore, __setMemoryEmbedFn } from '../../stores/memoryStore'
import { useSettingsStore } from '../../stores/settingsStore'
import { DEFAULT_SETTINGS } from '../constants'
import { restrictTranscript } from '../transcript-lineage'
import type { Conversation } from '../../types/chat'
import type { MemoryFile } from '../../types/agent-mode'

const id = 'synthetic-transfer-room'
const note = (key: string, scope?: string): MemoryFile => ({ id: key, scope, rendererOrigin: 'legacy-write', type: 'user', title: key,
  content: `Synthetic preference ${key}`, description: '', tags: [], source: 'manual', createdAt: 1, updatedAt: 1 })
const changeRoom = (patch: Partial<Conversation>) => useChatStore.setState(s => ({conversations:s.conversations.map(c => ({...c,...patch}))}))

beforeEach(() => {
  localStorage.clear()
  useCloudAuthStore.getState().setSignedOut()
  useMemoryStore.setState({entries:[note('global'), note('project-a','A'), note('project-b','B')], forgotten:[], activeMemoryOwner:null, memoryCollectionRevision:0})
  useMemoryBindings.setState({rooms:{}})
  useSettingsStore.setState({settings:{...DEFAULT_SETTINGS},personas:[],activePersonaId:undefined})
  useChatStore.setState({activeConversationId:id,conversations:[{id,title:'Transfer test',model:'fixture',systemPrompt:'',messages:[],createdAt:1,updatedAt:1} as Conversation]})
  __setMemoryEmbedFn(async () => [])
})
afterEach(() => { vi.restoreAllMocks(); __setMemoryEmbedFn() })

it('selects the no-argument legacy route only for an eligible unbound ordinary renderer collection', () => {
  const exportFile = vi.spyOn(useMemoryStore.getState(),'exportAsJSON')
  const choice = settingsMemoryTransferChoice('export',true)
  expect(choice.kind).toBe('legacy')
  const result = exportSettingsMemory('json',choice)
  expect(result.status).toBe('success')
  if(result.status==='success') {
    expect(result.kind).toBe('legacy')
    expect(JSON.parse(result.text).entries.map((e:MemoryFile) => e.id)).toEqual(['global','project-a','project-b'])
  }
  expect(exportFile).toHaveBeenCalledExactlyOnceWith()
  expect(choice.current()).toBe(false)
})

it('exports only the exact bound scope instead of the legacy collection', () => {
  changeRoom({memoryScope:'A'})
  expect(setRoomMemoryMode(id,false)).toBe(true)
  const exportFile = vi.spyOn(useMemoryStore.getState(),'exportAsJSON')
  const choice = settingsMemoryTransferChoice('export',true)
  expect(choice.kind).toBe('scoped')
  const result = exportSettingsMemory('json',choice)
  expect(result.status).toBe('success')
  if(result.status==='success') {
    expect(result.kind).toBe('scoped')
    expect(JSON.parse(result.text).entries.map((e:MemoryFile) => e.id)).toEqual(['project-a'])
  }
  expect(exportFile).toHaveBeenCalledTimes(1)
  expect(exportFile.mock.calls[0]).toHaveLength(1)
})

it.each(['probing','wrong-owner','missing-room','remote','group','private','protected','stale-binding'] as const)('denies %s without trying any export fallback', kind => {
  if(kind==='probing') useCloudAuthStore.setState({status:'probing',user:null})
  if(kind==='wrong-owner') useMemoryStore.setState({activeMemoryOwner:'another-owner'})
  if(kind==='missing-room') useChatStore.setState({activeConversationId:null})
  if(kind==='remote') changeRoom({remoteShared:true})
  if(kind==='group') changeRoom({groupModels:['a','b']})
  if(kind==='private') expect(setRoomMemoryMode(id,true)).toBe(true)
  if(kind==='protected') restrictTranscript(id)
  if(kind==='stale-binding') { expect(setRoomMemoryMode(id,false)).toBe(true); changeRoom({memoryScope:'B'}) }
  const exportFile = vi.spyOn(useMemoryStore.getState(),'exportAsJSON')
  const choice = settingsMemoryTransferChoice('export',true)
  expect(choice.kind).toBe('denied')
  expect(exportSettingsMemory('json',choice)).toEqual({status:'denied'})
  expect(exportFile).not.toHaveBeenCalled()
})

it.each(['account','scope','conversation','collection','private'] as const)('permanently revokes a watched choice after a transient %s change', kind => {
  const choice = settingsMemoryTransferChoice('export',true)
  expect(choice.kind).toBe('legacy')
  if(kind==='account') {useCloudAuthStore.setState({status:'probing',user:null});useCloudAuthStore.getState().setSignedOut()}
  if(kind==='scope') {changeRoom({memoryScope:'B'});changeRoom({memoryScope:undefined})}
  if(kind==='conversation') {useChatStore.setState({activeConversationId:'other'});useChatStore.setState({activeConversationId:id})}
  if(kind==='collection') {useMemoryStore.setState({memoryCollectionRevision:1});useMemoryStore.setState({memoryCollectionRevision:0})}
  if(kind==='private') {changeRoom({memoryOff:true});changeRoom({memoryOff:false})}
  const exportFile = vi.spyOn(useMemoryStore.getState(),'exportAsJSON')
  expect(exportSettingsMemory('json',choice)).toEqual({status:'denied'})
  expect(exportFile).not.toHaveBeenCalled()
})

it('treats cancellation as denial and closes the choice', () => {
  const cancel = new AbortController()
  const choice = settingsMemoryTransferChoice('export',true,cancel.signal)
  cancel.abort()
  const exportFile = vi.spyOn(useMemoryStore.getState(),'exportAsMarkdown')
  expect(exportSettingsMemory('md',choice)).toEqual({status:'denied'})
  expect(exportFile).not.toHaveBeenCalled()
})

it('does not recapture authority when the caller explicitly supplies an undefined decision', () => {
  const exportFile = vi.spyOn(useMemoryStore.getState(),'exportAsJSON')
  expect(exportSettingsMemory('json',undefined)).toEqual({status:'denied'})
  expect(exportFile).not.toHaveBeenCalled()
})

it('does not use an import decision to export the legacy collection', () => {
  const exportFile = vi.spyOn(useMemoryStore.getState(),'exportAsJSON')
  const choice = settingsMemoryTransferChoice('import',true)
  expect(choice.kind).toBe('legacy')
  expect(exportSettingsMemory('json',choice)).toEqual({status:'denied'})
  expect(exportFile).not.toHaveBeenCalled()
  expect(choice.current()).toBe(false)
})

it('reports cleanup failure as an error without attempting another route', () => {
  const exportFile = vi.spyOn(useMemoryStore.getState(),'exportAsJSON')
  const choice = settingsMemoryTransferChoice('export')
  choice.close=() => { throw new Error('synthetic cleanup error') }
  expect(exportSettingsMemory('json',choice)).toEqual({status:'error'})
  expect(exportFile).toHaveBeenCalledExactlyOnceWith()
})

it.each(['undefined','empty','throw','revoke'] as const)('does not reinterpret a scoped %s outcome as a legacy request', kind => {
  changeRoom({memoryScope:'A'})
  expect(setRoomMemoryMode(id,false)).toBe(true)
  const store = useMemoryStore.getState(), original = store.exportAsJSON
  const exportFile = vi.spyOn(store,'exportAsJSON').mockImplementation(transfer => {
    if(kind==='throw') throw new Error('synthetic export failure')
    if(kind==='undefined') return undefined as unknown as string
    if(kind==='empty') return ''
    const text=original(transfer)
    useCloudAuthStore.setState({status:'probing',user:null})
    return text
  })
  const result = exportSettingsMemory('json')
  expect(result).toEqual({status:kind==='throw'||kind==='undefined'?'error':'denied'})
  expect(exportFile).toHaveBeenCalledTimes(1)
  expect(exportFile.mock.calls[0]).toHaveLength(1)
  expect(exportFile.mock.calls[0][0]).toMatchObject({operation:'export',owner:'device',scope:'A'})
})
