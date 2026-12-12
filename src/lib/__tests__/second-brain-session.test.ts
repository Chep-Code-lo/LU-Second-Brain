import { createRejectionFence } from '../post-rejection'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { useChatStore } from '../../stores/chatStore'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { useMemoryStore, __setMemoryEmbedFn } from '../../stores/memoryStore'
import { useModelStore } from '../../stores/modelStore'
import { useProviderStore } from '../../stores/providerStore'
import { useMemoryBindings, roomMemoryContext, setRoomMemoryMode, captureMemoryAccess, settingsMemoryTransfer, readableEntry } from '../memory-policy-session'
import { bindMemoryRun, scopedToolMemory, savePendingMemory } from '../scoped-memory-writes'
import { beginAgentRun, endAgentRun } from '../../api/agent-context'
import { extractMemoriesFromPair } from '../../hooks/useMemory'
import { withMemorySyncSession } from '../../api/cloud/memory-sync'
import { WorkflowEngine } from '../workflow-engine'
import type { AgentWorkflow } from '../../types/agent-workflows'
import type { MemoryFile } from '../../types/agent-mode'
import type { Conversation } from '../../types/chat'
const room = 'fixture-room'
const model = 'openai::fixture'
const endpoint = 'http://127.0.0.1:8127/v1'
const draft = {type:'user' as const,title:'fixture taste',description:'sample record',content:'fixture taste is vanilla',tags:[]}
const entry = (id:string,scope?:string):MemoryFile => ({...draft,id,scope,source:'synthetic',managedLocal:true,rendererOrigin:'managed-write',createdAt:1,updatedAt:2})
const capture = () => captureMemoryAccess(room,model)
const store = () => useMemoryStore.getState()
const workflow:AgentWorkflow = {id:'fixture-workflow',name:'sample',description:'',icon:'',variables:{},createdAt:1,
  updatedAt:1,isBuiltIn:false,steps:[{id:'write',label:'write',type:'memory_save',memorySave:{
    type:'user',titleTemplate:'workflow fixture',contentTemplate:'Only for this synthetic room'}}]}
const callbacks = {onStepStart:vi.fn(),onStepComplete:vi.fn(),onStepError:vi.fn(),onWaitingForInput:vi.fn(),onComplete:vi.fn(),onError:vi.fn()}
beforeEach(()=>{
  __setMemoryEmbedFn(async()=>[])
  useCloudAuthStore.setState({status:'signed-out',user:null})
  useMemoryStore.setState({entries:[],activeMemoryOwner:null,memoryCollectionRevision:0})
  useMemoryBindings.setState({rooms:{}})
  useChatStore.setState({activeConversationId:room,conversations:[{id:room,title:'fixture',messages:[],model,systemPrompt:'',createdAt:1,updatedAt:1,memoryScope:'fixture-project'} as Conversation]})
  useModelStore.setState({activeModel:model})
  useProviderStore.setState(s=>({providers:{...s.providers,openai:{...s.providers.openai,enabled:true,managed:true,baseUrl:endpoint}}}))
})
afterEach(()=>{ __setMemoryEmbedFn(); vi.restoreAllMocks() })
describe('trusted session and storage adapters',()=>{
  it('requires an explicit room binding before use and denies unscoped retrieval',async()=>{
    useMemoryStore.setState({entries:[entry('legacy')]})
    expect(capture()).toBeNull()
    expect(store().searchMemories('vanilla')).toEqual([])
    expect(await store().getMemoriesForPromptAsync('',8192)).toBe('')
    expect(setRoomMemoryMode(room,false)).toBe(true)
    const access=capture()!
    expect(store().getMemoriesForPrompt('',8192,{eligible:e=>readableEntry(access.context,e,'retrieve')})).toContain('vanilla')
    access.close()
  })
  it('isolates projects and review candidates in the real retrieval store',async()=>{
    setRoomMemoryMode(room,false)
    const access=capture()!
    const other={...entry('other','second-project'),title:'hidden project',content:'hidden project'}
    const pending={...entry('pending'),tags:['needs-review'],title:'pending evidence',content:'pending evidence'}
    useMemoryStore.setState({entries:[entry('visible','fixture-project'),other,pending]})
    const result=await store().getMemoryContextAsync('',8192,{eligible:e=>readableEntry(access.context,e,'retrieve')})
    expect(result.memoryIds).toEqual(['visible'])
    access.close()
  })
  it('private toggle revokes queued work through an off/on cycle',async()=>{
    setRoomMemoryMode(room,false)
    const access=capture()!
    const completion=Promise.resolve().then(()=>savePendingMemory(access,draft))
    setRoomMemoryMode(room,true)
    expect(capture()).toBeNull()
    setRoomMemoryMode(room,false)
    expect(access.signal.aborted).toBe(true)
    expect(await completion).toBe('')
    expect(store().entries).toEqual([])
    access.close()
  })
  it('invalidates delayed extraction on scope replacement and retains the transcript',async()=>{
    setRoomMemoryMode(room,false)
    const access=capture()!
    const old=useChatStore.getState().conversations
    useChatStore.setState({conversations:old.map(c=>({...c,memoryScope:'other'}))})
    useChatStore.setState({conversations:old})
    await extractMemoriesFromPair('sample','synthetic response '.repeat(20),room,{access,digest:true})
    expect(access.signal.aborted).toBe(true)
    expect(store().entries).toHaveLength(0)
    expect(useChatStore.getState().conversations).toBe(old)
    access.close()
  })
  it('discards retrieval while active account changes',async()=>{
    setRoomMemoryMode(room,false)
    const access=capture()!
    const eligible=(e:MemoryFile)=>access.current() && readableEntry(access.context,e,'retrieve')
    useMemoryStore.setState({entries:[entry('old')]})
    let release!:()=>void
    const wait=new Promise<void>(r=>{release=r})
    __setMemoryEmbedFn(async()=>{await wait;return [[]]})
    const work=store().getMemoryContextAsync('fixture',8192,{eligible})
    useMemoryStore.setState({activeMemoryOwner:'second',memoryCollectionRevision:1,entries:[entry('second')]})
    release()
    expect((await work).text).toBe('')
    expect(access.current()).toBe(false)
    access.close()
  })
  it('denies group and remote rooms even with a previous binding',()=>{
    setRoomMemoryMode(room,false)
    const rooms=useChatStore.getState().conversations
    for(const patch of [{groupModels:['one','two']},{remoteShared:true},{mode:'remote' as const}]){
      useChatStore.setState({conversations:rooms.map(c=>({...c,...patch}))})
      expect(roomMemoryContext(room)).toBeNull()
    }
  })
  it('denies unknown and remote destinations even when a provider is labelled managed',()=>{
    setRoomMemoryMode(room,false)
    const access=capture()!
    expect(access.allow('inject',endpoint+'/chat/completions')).toBe(true)
    expect(access.allow('inject','https://fixture.invalid/chat/completions')).toBe(false)
    useProviderStore.setState(s=>({providers:{...s.providers,openai:{...s.providers.openai,baseUrl:'https://fixture.invalid/v1'}}}))
    expect(capture()).toBeNull()
    expect(access.current()).toBe(false)
    access.close()
  })
  it('tool cannot enumerate records, mutate another scope or resume an ended run',()=>{
    setRoomMemoryMode(room,false)
    useMemoryStore.setState({entries:[{...entry('hidden','other'),tags:['needs-review']}]})
    const run=beginAgentRun({conversationId:room})
    run.abortSignal=new AbortController().signal
    bindMemoryRun(run,model)
    try {
      expect(scopedToolMemory({action:'search',query:'fixture'},run).text).not.toContain('vanilla')
      scopedToolMemory({action:'remove',id:'hidden'},run)
      expect(store().entries.map(e=>e.id)).toEqual(['hidden'])
      scopedToolMemory({action:'add',content:'sample in trusted scope',scope:'other'},run)
      expect(store().entries.find(e=>e.content==='sample in trusted scope')).toMatchObject({scope:'fixture-project',tags:expect.arrayContaining(['needs-review'])})
    } finally { endAgentRun(run) }
    const count=store().entries.length
    scopedToolMemory({action:'add',content:'resume declined fixture'},run)
    expect(store().entries).toHaveLength(count)
  })
  it('workflow cannot silently write global when the room has no binding',async()=>{
    await new WorkflowEngine(workflow,room,callbacks,async()=>false).run()
    expect(store().entries).toEqual([])
    expect(callbacks.onStepError).toHaveBeenCalled()
  })
  it('workflow saves into its trusted project for review',async()=>{
    setRoomMemoryMode(room,false)
    await new WorkflowEngine(workflow,room,callbacks,async()=>false).run()
    expect(store().entries[0]).toMatchObject({scope:'fixture-project',tags:expect.arrayContaining(['needs-review'])})
  })
  it('file metadata cannot confirm an imported hypothesis or bind another project',()=>{
    setRoomMemoryMode(room,false)
    const transfer=settingsMemoryTransfer('import')
    const input=JSON.stringify({version:1,owner:'device',scope:'fixture-project',entries:[{...entry('a'),confirmedAt:1},{...entry('b','other'),content:'other'}]})
    expect(store().importFromJSON(input,transfer).added).toBe(1)
    expect(store().entries[0]).toMatchObject({scope:'fixture-project',tags:['needs-review'],confirmedAt:undefined})
    expect(readableEntry(roomMemoryContext(room)!,store().entries[0],'read')).toBe(false)
    setRoomMemoryMode(room,true)
    expect(store().importFromJSON(input,transfer).added).toBe(0)
  })
  it('permits only explicit scope-local exports',()=>{
    setRoomMemoryMode(room,false)
    useMemoryStore.setState({entries:[entry('one','fixture-project'),entry('two','other'),{...entry('secret','fixture-project'),sensitive:true}]})
    expect(store().exportAsJSON()).toBe('')
    expect(JSON.parse(store().exportAsJSON(settingsMemoryTransfer('export'))).entries.map((e:MemoryFile)=>e.id)).toEqual(['one'])
  })
  it('blocks full collection sync before authentication or transport',async()=>{
    const transport=vi.fn()
    await expect(withMemorySyncSession('sample',transport)).rejects.toMatchObject({kind:'consent'})
    expect(transport).not.toHaveBeenCalled()
  })
})

it('latched No aborts memory access while its original run is still open', () => {
  setRoomMemoryMode(room,false)
  const run = beginAgentRun({ conversationId: room })
  const controller = new AbortController()
  run.abortSignal = controller.signal
  bindMemoryRun(run,model)
  try {
    const fence = createRejectionFence(() => controller.abort())
    const refusal = { id:'fixture-call',toolName:'fixture',status:'rejected',outcome:'user_denied',result:'declined', dispatchedArgs:{}, argsHash:'fixture', startedAt:1, completedAt:2, durationMs:1, cacheHit:false, schemaValidated:true } as const
    fence.latch(refusal)
    expect(fence.terminal).toBe(refusal)
    scopedToolMemory({action:'add',content:'Resume the synthetic declined task'},run)
    expect(store().entries).toEqual([])
  } finally { endAgentRun(run) }
})

it.each(['owner','room','project','persona','provider','private'] as const)('revokes an outstanding lease after a transient %s switch', change => {
  expect(setRoomMemoryMode(room,false)).toBe(true)
  const access=capture()!
  expect(access.allow('inject')).toBe(true)
  if (change==='owner') {
    useCloudAuthStore.setState({status:'probing'})
    useCloudAuthStore.setState({status:'signed-out'})
  } else if (change==='room') {
    useChatStore.setState({activeConversationId:null})
    useChatStore.setState({activeConversationId:room})
  } else if (change==='project' || change==='persona') {
    const original=useChatStore.getState().conversations
    useChatStore.setState({conversations:original.map(c => change==='project' ? {...c,memoryScope:'other'} : {...c,personaEnabled:true,personaId:'unknown-persona'})})
    useChatStore.setState({conversations:original})
  } else if (change==='provider') {
    useModelStore.setState({activeModel:'another::model'})
    useModelStore.setState({activeModel:model})
  } else {
    setRoomMemoryMode(room,true)
    setRoomMemoryMode(room,false)
  }
  expect(access.signal.aborted).toBe(true)
  expect(access.allow('inject')).toBe(false)
  expect(savePendingMemory(access,draft)).toBe('')
  access.close()
})
