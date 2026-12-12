// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it } from 'vitest'
import { beginAgentRun, endAgentRun, isAgentRunOpen, type AgentRunContext } from '../../api/agent-context'
import { APPROVE_ALL } from '../../api/agents/tool-executor'
import { captureContinuation } from '../continuation-authorization'
import { captureInvokedWorkflowMemory, captureWorkflowMemory, inheritWorkflowMemory, saveWorkflowMemory, bindMemoryRun, runMemoryAccess } from '../scoped-memory-writes'
import { setRoomMemoryMode, useMemoryBindings } from '../memory-policy-session'
import { useChatStore } from '../../stores/chatStore'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { useMemoryStore, __setMemoryEmbedFn } from '../../stores/memoryStore'
import { useModelStore } from '../../stores/modelStore'
import { useProviderStore } from '../../stores/providerStore'
import { useSettingsStore } from '../../stores/settingsStore'
import { DEFAULT_SETTINGS } from '../constants'
import { WorkflowEngine } from '../workflow-engine'
import { __resetRunLanesForTests } from '../run-lanes'
import type { AgentWorkflow } from '../../types/agent-workflows'

const room='invoked-workflow-fixture',model='ollama::fixture'
const draft={type:'reference' as const,title:'Synthetic invoked workflow',description:'',content:'Synthetic renderer-only amber result',tags:['workflow']}
const runs:Array<{run:AgentRunContext;token:string;auth:ReturnType<typeof captureContinuation>}>=[]
function begin(){
  const run=beginAgentRun({conversationId:room,chatId:room}),cancel=new AbortController()
  run.abortSignal=cancel.signal
  const auth=captureContinuation(room)
  run.continuation={model:useModelStore.getState().activeModel!,check:auth.check}
  runs.push({run,token:run.token,auth})
  return {run,cancel,auth}
}
beforeEach(()=>{
  localStorage.clear();__resetRunLanesForTests()
  useCloudAuthStore.getState().setSignedOut()
  useMemoryStore.setState({entries:[],forgotten:[],activeMemoryOwner:null,memoryCollectionRevision:0})
  useMemoryBindings.setState({rooms:{}})
  useSettingsStore.setState({settings:{...DEFAULT_SETTINGS},personas:[],activePersonaId:undefined})
  useChatStore.setState({activeConversationId:room,conversations:[{id:room,title:'Synthetic workflow',model,memoryScope:'A',
    systemPrompt:'',messages:[],createdAt:1,updatedAt:1}]})
  useModelStore.setState({activeModel:model})
  useProviderStore.setState(s=>({providers:{...s.providers,ollama:{...s.providers.ollama,enabled:true}}}))
  __setMemoryEmbedFn(async()=>[])
})
afterEach(()=>{runs.splice(0).forEach(({run,token,auth})=>{run.token=token;endAgentRun(run);auth.close()});__setMemoryEmbedFn()})

it('issues a separate renderer-write capability for an ordinary live invoking run, never a native repository grant',()=>{
  const {run}=begin(),access=captureInvokedWorkflowMemory(run,new AbortController().signal)!
  try {
    expect(access.current()).toBe(true)
    expect(saveWorkflowMemory(access,draft)).toMatchObject({pendingReview:false})
    expect(useMemoryStore.getState().entries).toEqual([expect.objectContaining({...draft,scope:'A',source:room})])
  } finally {access.close()}
  expect(isAgentRunOpen(run.token)).toBe(true)
})

it.each(['closed','cancelled','missing-signal','missing-continuation','wrong-token','wrong-room','wrong-model','wrong-owner','private','null-binding','undefined-binding','stale-binding'] as const)(
  'denies %s invocation without falling back from a failed scoped authority',kind=>{
    // Capture a real continuation AFTER the malformed binding exists. A stale
    // continuation alone must not make these binding-presence controls pass.
    if(kind==='private')expect(setRoomMemoryMode(room,true)).toBe(true)
    if(kind==='wrong-owner')useMemoryStore.setState({activeMemoryOwner:'foreign'})
    if(kind==='null-binding')useMemoryBindings.setState({rooms:{[room]:null as never}})
    if(kind==='undefined-binding')useMemoryBindings.setState({rooms:{[room]:undefined as never}})
    if(kind==='stale-binding')useMemoryBindings.setState({rooms:{[room]:{owner:'account/foreign',conversation:room,project:'A',privateMemory:false,epoch:1,personaSelection:'[]'}}})
    const {run,cancel}=begin()
    if(kind==='closed')endAgentRun(run)
    if(kind==='cancelled')cancel.abort()
    if(kind==='missing-signal')run.abortSignal=undefined
    if(kind==='missing-continuation')run.continuation=undefined
    if(kind==='wrong-token')run.token='not-an-open-run'
    if(kind==='wrong-room')run.conversationId='foreign-room'
    if(kind==='wrong-model')useModelStore.setState({activeModel:'ollama::foreign'})
    const access=captureInvokedWorkflowMemory(run,new AbortController().signal)
    expect(access).toBeNull()
    expect(saveWorkflowMemory(access,draft).id).toBe('')
    expect(useMemoryStore.getState().entries).toEqual([])
  })

it.each(['run-close','run-cancel','workflow-cancel','revocation','account','project','private-binding'] as const)('rejects a late write after %s',kind=>{
  const {run,cancel,auth}=begin(),workflowCancel=new AbortController()
  const access=captureInvokedWorkflowMemory(run,workflowCancel.signal)!
  if(kind==='run-close')endAgentRun(run)
  if(kind==='run-cancel')cancel.abort()
  if(kind==='workflow-cancel')workflowCancel.abort()
  if(kind==='revocation')auth.revoke()
  if(kind==='account'){useCloudAuthStore.setState({status:'probing',user:null});useCloudAuthStore.getState().setSignedOut()}
  if(kind==='project'){
    useChatStore.setState(s=>({conversations:s.conversations.map(c=>({...c,memoryScope:'B'}))}))
    useChatStore.setState(s=>({conversations:s.conversations.map(c=>({...c,memoryScope:'A'}))}))
  }
  if(kind==='private-binding'){setRoomMemoryMode(room,true);useMemoryBindings.setState({rooms:{}})}
  try{
    expect(saveWorkflowMemory(access,draft).id).toBe('')
    expect(useMemoryStore.getState().entries).toEqual([])
  }finally{access.close()}
})

it('retains managed pending-review authority without closing the parent grant when the workflow finishes',()=>{
  const managed='openai::fixture'
  useModelStore.setState({activeModel:managed})
  useProviderStore.setState(s=>({providers:{...s.providers,openai:{...s.providers.openai,enabled:true,managed:true,baseUrl:'http://127.0.0.1:12731/v1'}}}))
  expect(setRoomMemoryMode(room,false)).toBe(true)
  const {run}=begin();bindMemoryRun(run,managed)
  const access=captureInvokedWorkflowMemory(run,new AbortController().signal)!
  expect(saveWorkflowMemory(access,draft).pendingReview).toBe(true)
  expect(useMemoryStore.getState().entries[0].tags).toContain('needs-review')
  access.close()
  expect(runMemoryAccess(run)?.current()).toBe(true)
})

it('does not resurrect a forgotten renderer record in the invoking-run path',()=>{
  const {run}=begin(),access=captureInvokedWorkflowMemory(run,new AbortController().signal)!
  try{
    const first=saveWorkflowMemory(access,draft)
    expect(first.id).toBeTruthy()
    useMemoryStore.getState().removeMemory(first.id)
    expect(saveWorkflowMemory(access,draft).id).toBe('')
    expect(useMemoryStore.getState().entries).toEqual([])
  }finally{access.close()}
})

it('a real invoked workflow paused for input cannot save after account revocation',async()=>{
  let waiting!:()=>void
  const paused=new Promise<void>(resolve=>{waiting=resolve})
  const workflow:AgentWorkflow={id:'bound-workflow',name:'Bound workflow',description:'',icon:'Zap',variables:{},isBuiltIn:false,createdAt:1,updatedAt:1,
    steps:[{id:'pause',type:'user_input',label:'Pause',userInputPrompt:'Synthetic continuation input'},
      {id:'save',type:'memory_save',label:'Save',memorySave:{type:'reference',titleTemplate:'Synthetic',contentTemplate:'Synthetic protected write boundary',tags:[]}}]}
  const {run}=begin()
  const engine=new WorkflowEngine(workflow,'tool-execution',{onStepStart(){},onStepComplete(){},onStepError(){},onWaitingForInput:waiting,onComplete(){},onError(){}},APPROVE_ALL,{},0,null,run)
  const result=engine.run()
  await paused
  useCloudAuthStore.setState({status:'probing',user:null});useCloudAuthStore.getState().setSignedOut()
  engine.provideUserInput('Continue')
  expect((await result).at(-1)?.status).toBe('failed')
  expect(useMemoryStore.getState().entries).toEqual([])
})


it('a nested engine borrows an issued renderer capability without trusting a synthetic run token',()=>{
  const parentCancel=new AbortController(),childCancel=new AbortController()
  const access=captureWorkflowMemory(room,parentCancel.signal)!
  const run={token:'workflow-fixture',chatId:null,conversationId:room,workspace:null,artifactMode:false,readOnlyShellTurn:false,mode:null,artifacts:[],abortSignal:parentCancel.signal}
  const issued=inheritWorkflowMemory(run,access,parentCancel.signal)
  const child=captureInvokedWorkflowMemory(issued,childCancel.signal)!
  expect(child.current()).toBe(true)
  expect(saveWorkflowMemory(child,draft).id).toBeTruthy()
  // Shape and token alone cannot copy the in-process capability.
  expect(captureInvokedWorkflowMemory({...issued},childCancel.signal)).toBeNull()
  parentCancel.abort()
  expect(child.current()).toBe(false)
  expect(saveWorkflowMemory(child,{...draft,content:'Late nested write'}).id).toBe('')
  child.close();access.close()
})

it('a nested engine cannot manufacture authority from a structural fake or denied parent',()=>{
  const {run}=begin(),cancel=new AbortController()
  const fake={kind:'legacy-workflow-write' as const,conversation:room,scope:'A',current:()=>true,close(){}}
  inheritWorkflowMemory(run,fake,cancel.signal)
  expect(captureInvokedWorkflowMemory(run,cancel.signal)).toBeNull()
  expect(useMemoryStore.getState().entries).toEqual([])
})
