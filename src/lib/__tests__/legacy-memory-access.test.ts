// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { captureChatMemoryAccess, captureLegacyMemoryAccess, chatMemoryEligible } from '../legacy-memory-access'
import { rendererMemoryClass } from '../memory-ingestion'
import { captureDocumentRoom, documentRoomIdentity, settingsMemoryTransfer, setRoomMemoryMode, useMemoryBindings } from '../memory-policy-session'
import { useChatStore } from '../../stores/chatStore'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { useMemoryStore, __setMemoryEmbedFn } from '../../stores/memoryStore'
import { useModelStore } from '../../stores/modelStore'
import { useProviderStore } from '../../stores/providerStore'
import { useSettingsStore } from '../../stores/settingsStore'
import { DEFAULT_SETTINGS } from '../constants'
import { getOllamaBase, setOllamaBase } from '../../api/backend'
import { restrictTranscript } from '../transcript-lineage'
import type { Conversation } from '../../types/chat'
import type { MemoryFile } from '../../types/agent-mode'

const model = 'ollama::fixture'
const room = 'legacy-fixture'
const entry = (scope?: string): MemoryFile => ({id:'legacy', type:'user', title:'Tea', description:'', content:'Ordinary synthetic tea preference',
  source:'manual', rendererOrigin:'legacy-write', tags:[], scope, createdAt:1, updatedAt:1})
let originalBase: string
beforeEach(() => {
  localStorage.clear()
  originalBase = getOllamaBase()
  setOllamaBase('http://localhost:11434')
  useCloudAuthStore.getState().setSignedOut()
  useMemoryStore.setState({entries:[], activeMemoryOwner:null, memoryCollectionRevision:0})
  useMemoryBindings.setState({rooms:{}})
  useSettingsStore.setState({settings:{...DEFAULT_SETTINGS}, personas:[], activePersonaId:undefined})
  useChatStore.setState({activeConversationId:room, conversations:[{id:room, title:'Legacy', model, messages:[],
    systemPrompt:'',createdAt:1,updatedAt:1} as Conversation]})
  useModelStore.setState({activeModel:model})
  useProviderStore.setState(s => ({providers:{...s.providers,ollama:{...s.providers.ollama,enabled:true}}}))
  __setMemoryEmbedFn(async () => [])
})
afterEach(() => { setOllamaBase(originalBase); __setMemoryEmbedFn(); vi.restoreAllMocks() })

it('selects only ordinary global and matching-project renderer entries without a native grant', () => {
  useChatStore.setState(s=>({conversations:s.conversations.map(c=>({...c,memoryScope:'A'}))}))
  const access = captureChatMemoryAccess(room, model)!
  try {
    expect(access.allow('inject')).toBe(true)
    expect(chatMemoryEligible(access, entry())).toBe(true)
    expect(chatMemoryEligible(access, entry('A'))).toBe(true)
    expect(chatMemoryEligible(access, entry('B'))).toBe(false)
    expect(chatMemoryEligible(access, {...entry(),sensitive:true})).toBe(false)
    expect(chatMemoryEligible(access, {...entry(),tags:['needs-review']})).toBe(false)
    expect(chatMemoryEligible(access, {...entry('A'), managedLocal:true, confirmedAt:1})).toBe(false)
    expect(chatMemoryEligible(access, {...entry('A'), tags:['needs-review'], confirmedAt:1})).toBe(false)
    expect(access.allow('export')).toBe(false)
    expect(access.allow('inject','https://outside.invalid/api/chat')).toBe(false)
  } finally { access.close() }
})

it.each(['probing','wrong-owner','inactive','private','remote','group','protected'] as const)('denies %s rooms', kind => {
  if (kind==='probing') useCloudAuthStore.setState({status:'probing',user:null})
  if (kind==='wrong-owner') useMemoryStore.setState({activeMemoryOwner:'foreign'})
  if (kind==='inactive') useChatStore.setState({activeConversationId:'other'})
  if (kind==='private') useChatStore.setState(s=>({conversations:s.conversations.map(c=>({...c,memoryOff:true}))}))
  if (kind==='remote') useChatStore.setState(s=>({conversations:s.conversations.map(c=>({...c,remoteShared:true}))}))
  if (kind==='group') useChatStore.setState(s=>({conversations:s.conversations.map(c=>({...c,groupModels:['one','two']}))}))
  if (kind==='protected') restrictTranscript(room)
  expect(captureLegacyMemoryAccess(room,model)).toBeNull()
})

it.each(['account','project','route','model','settings','collection','binding','conversation'] as const)('permanently revokes on %s changes including an off/on cycle', kind => {
  const access = captureChatMemoryAccess(room,model)!
  const changeRoom = (patch: Partial<Conversation>) => useChatStore.setState(s=>({conversations:s.conversations.map(c=>({...c,...patch}))}))
  if(kind==='account') {useCloudAuthStore.setState({status:'probing',user:null});useCloudAuthStore.getState().setSignedOut()}
  if(kind==='project') {changeRoom({memoryScope:'B'});changeRoom({memoryScope:undefined})}
  if(kind==='route') {setOllamaBase('http://localhost:11435');setOllamaBase('http://localhost:11434')}
  if(kind==='model') {useModelStore.setState({activeModel:'ollama::other'});useModelStore.setState({activeModel:model})}
  if(kind==='settings') {const settings=useMemoryStore.getState().settings;useMemoryStore.setState({settings:{...settings,autoExtractEnabled:false}});useMemoryStore.setState({settings})}
  if(kind==='collection') useMemoryStore.setState({memoryCollectionRevision:1})
  if(kind==='binding') {setRoomMemoryMode(room,true);useMemoryBindings.setState({rooms:{}})}
  if(kind==='conversation') {useChatStore.setState({activeConversationId:'other'});useChatStore.setState({activeConversationId:room})}
  expect(access.current()).toBe(false)
  expect(access.signal.aborted).toBe(true)
  access.close()
})

it('cancellation and close revoke legacy access without granting a protected native capability', () => {
  const cancel = new AbortController()
  const access = captureChatMemoryAccess(room,model,cancel.signal)!
  cancel.abort()
  expect(access.current()).toBe(false)
  expect(access.signal.aborted).toBe(true)
  access.close()
})

it('never falls back from a private or stale explicit binding', () => {
  expect(setRoomMemoryMode(room,true)).toBe(true)
  expect(captureChatMemoryAccess(room,model)).toBeNull()
  expect(setRoomMemoryMode(room,false)).toBe(true)
  // A managed binding cannot become an unbound Ollama legacy authority.
  expect(captureChatMemoryAccess(room,model)).toBeNull()
})

it.each([null, undefined])('an existing corrupt binding %s cannot select legacy access', binding => {
  useMemoryBindings.setState({rooms:{[room]:binding as never}})
  expect(Object.prototype.hasOwnProperty.call(useMemoryBindings.getState().rooms,room)).toBe(true)
  expect(captureLegacyMemoryAccess(room,model)).toBeNull()
  expect(captureChatMemoryAccess(room,model)).toBeNull()
})

it.each([null, undefined])('an existing corrupt binding %s cannot select unbound Document Chat authority', binding => {
  const valid = captureDocumentRoom(room)!
  expect(valid.current()).toBe(true)
  useMemoryBindings.setState({rooms:{[room]:binding as never}})
  expect(documentRoomIdentity()).toBeNull()
  expect(captureDocumentRoom(room)).toBeNull()
  expect(valid.current()).toBe(false)
  useMemoryBindings.setState({rooms:{}})
  expect(valid.current()).toBe(false)
  valid.close()
  const fresh = captureDocumentRoom(room)!
  expect(fresh.current()).toBe(true)
  fresh.close()
})

it('preserves managed classification after review, editing and legacy file import', () => {
  const store = useMemoryStore.getState()
  const id = store.addMemory({...entry('A'), managedLocal:true})
  expect(id).toBeTruthy()
  store.confirmMemory(id)
  store.updateMemory(id, { tags:[] })
  store.importFromJSON(JSON.stringify({ entries:[{...entry('A'), id, content:'Replaced by import'}] }))
  const saved = useMemoryStore.getState().entries.find(e => e.id === id)!
  expect(saved.content).toBe('Ordinary synthetic tea preference')
  expect(saved.managedLocal).toBe(true)
  expect(JSON.parse(store.exportAsJSON()).entries).toEqual([])
})

it('retains unmarked historical records through edit and review without admitting them', async () => {
  const unknown = {...entry(), rendererOrigin:undefined}
  const store = useMemoryStore.getState()
  useMemoryStore.setState({entries:[unknown]})
  store.updateMemory(unknown.id, {title:'Reviewed history'})
  store.confirmMemory(unknown.id)
  store.setMemoryPinned(unknown.id, true)
  const saved = useMemoryStore.getState().entries[0]
  expect(saved.title).toBe('Reviewed history')
  expect(rendererMemoryClass(saved)).toBe('unknown')
  expect(store.getMemoriesForPrompt('history',8192,{eligible:() => true})).toBe('')
  expect(await store.getMemoriesForPromptAsync('history',8192)).toBe('')
  expect(store.searchMemories('history')).toEqual([])
  expect(JSON.parse(store.exportAsJSON()).entries).toEqual([])
  expect(await store.ensureMemoryEmbeddings(8,() => true)).toBe(0)
  const merged = useMemoryStore.persist.getOptions().merge!
  const hydrated = merged({entries:[saved]}, store)
  expect(hydrated.entries[0]).toEqual(saved)
  expect(rendererMemoryClass(hydrated.entries[0])).toBe('unknown')
})

it('a file cannot attest its origin; only an actual scoped import creates a new managed draft', () => {
  const store = useMemoryStore.getState()
  const file = {...entry(),rendererOrigin:'legacy-write'}
  expect(store.importFromJSON(JSON.stringify([file])).added).toBe(1)
  expect(rendererMemoryClass(useMemoryStore.getState().entries[0])).toBe('unknown')
  expect(useMemoryStore.getState().entries[0].rendererOrigin).toBe('untrusted-import')
  useChatStore.setState(s=>({conversations:s.conversations.map(c=>({...c,memoryScope:'A'}))}))
  expect(setRoomMemoryMode(room,false)).toBe(true)
  const consent = settingsMemoryTransfer('import')!
  const scoped = {...file,id:'scoped',scope:'A'}
  expect(store.importFromJSON(JSON.stringify({version:1,owner:'device',scope:'A',entries:[scoped]}),consent).added).toBe(1)
  const saved = useMemoryStore.getState().entries.find(e=>e.scope==='A')!
  expect(rendererMemoryClass(saved)).toBe('managed')
  expect(saved.tags).toContain('needs-review')
  store.confirmMemory(saved.id)
  const exported = JSON.parse(store.exportAsJSON(settingsMemoryTransfer('export'))).entries
  expect(exported).toHaveLength(1)
  expect(exported[0].managedLocal).toBe(true)
  const hydrated = useMemoryStore.persist.getOptions().merge!({entries:[saved]},store)
  expect(rendererMemoryClass(hydrated.entries[0])).toBe('managed')
})

it.each([undefined, 'untrusted-import'] as const)('an explicit new manual fact preserves the %s original without reclassifying it', rendererOrigin => {
  const original: MemoryFile = {...entry(), rendererOrigin}
  const store = useMemoryStore.getState()
  useMemoryStore.setState({entries:[original]})
  expect(store.addMemory({...entry(),source:'auto:extraction'}, {auto:true})).toBe('')
  const id = store.addMemory({...entry(), source:'manual'})
  expect(id).toBeTruthy()
  const saved = useMemoryStore.getState().entries
  expect(saved).toHaveLength(2)
  expect(saved[0]).toBe(original)
  expect(rendererMemoryClass(saved[0])).toBe('unknown')
  expect(saved[1]).toMatchObject({id,rendererOrigin:'legacy-write',source:'manual'})
  expect(JSON.parse(store.exportAsJSON()).entries.map((e: MemoryFile) => e.id)).toEqual([id])
  const hydrated = useMemoryStore.persist.getOptions().merge!({entries:[original]},store)
  expect(hydrated.entries[0].rendererOrigin).toBe(rendererOrigin)
})

it('a Markdown file remains untrusted after review and editing', () => {
  const store = useMemoryStore.getState()
  expect(store.importFromMarkdown('# Memory\n\n## User\n\n- **Tea**, Ordinary synthetic tea preference\n').added).toBe(1)
  const original = useMemoryStore.getState().entries[0]
  expect(original.rendererOrigin).toBe('untrusted-import')
  store.confirmMemory(original.id)
  store.updateMemory(original.id,{title:'Reviewed imported text'})
  const saved = useMemoryStore.getState().entries[0]
  expect(saved.rendererOrigin).toBe('untrusted-import')
  expect(rendererMemoryClass(saved)).toBe('unknown')
  expect(store.getMemoriesForPrompt('',8192,{eligible:() => true})).toBe('')
  expect(JSON.parse(store.exportAsJSON()).entries).toEqual([])
})

it('a file cannot claim that its data passed an explicit local import review', () => {
  const store = useMemoryStore.getState()
  expect(store.importFromJSON(JSON.stringify([{...entry(),rendererOrigin:'reviewed-import'}])).added).toBe(1)
  const imported = useMemoryStore.getState().entries[0]
  expect(imported.rendererOrigin).toBe('untrusted-import')
  store.confirmMemory(imported.id)
  expect(rendererMemoryClass(useMemoryStore.getState().entries[0])).toBe('unknown')
  expect(store.getMemoriesForPrompt('',8192)).toBe('')
})
