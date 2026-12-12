// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { executeSessionSearch } from '../builtin-tools'
import { beginAgentRun, endAgentRun, type AgentRunContext } from '../../agent-context'
import { captureContinuation } from '../../../lib/continuation-authorization'
import { restrictTranscript } from '../../../lib/transcript-lineage'
import { useMemoryBindings } from '../../../lib/memory-policy-session'
import { useChatStore } from '../../../stores/chatStore'
import { useCloudAuthStore } from '../../../stores/cloudAuthStore'
import { useModelStore } from '../../../stores/modelStore'
import { useMemoryStore } from '../../../stores/memoryStore'
import type { Conversation } from '../../../types/chat'

const model = 'ollama::synthetic', marker = 'saffron-session-marker'
let current: string, previous: string
const runs: Array<{run:AgentRunContext; authority:ReturnType<typeof captureContinuation>}> = []
function roomWith(text: string): string {
  const chat = useChatStore.getState(), id = chat.createConversation(model,'')
  chat.addMessage(id,{id:id+'-msg',role:'user',content:text,timestamp:Date.UTC(2026,11,6)})
  return id
}
function patch(id: string, data: Partial<Conversation>) {
  useChatStore.setState(s=>({conversations:s.conversations.map(c=>c.id===id?{...c,...data}:c)}))
}
function runForCurrent() {
  useChatStore.getState().setActiveConversation(current)
  const run = beginAgentRun({chatId:current,conversationId:current})
  const controller = new AbortController()
  run.abortSignal = controller.signal
  const authority = captureContinuation(current)
  run.continuation = {model,check:authority.check}
  runs.push({run,authority})
  return {run,controller}
}
beforeEach(() => {
  localStorage.clear()
  useCloudAuthStore.getState().setSignedOut()
  useMemoryStore.setState({activeMemoryOwner:null,memoryCollectionRevision:0})
  useMemoryBindings.setState({rooms:{}})
  useChatStore.setState({conversations:[],activeConversationId:null})
  useModelStore.setState({activeModel:model})
  previous = roomWith('Earlier ordinary discussion: '+marker)
  current = roomWith('Current instruction, not an earlier result: '+marker)
  patch(current,{memoryScope:'project-A'})
  patch(previous,{memoryScope:'project-A',title:'Earlier synthetic history'})
})
afterEach(() => {
  runs.splice(0).forEach(({run,authority})=>{endAgentRun(run);authority.close()})
  vi.restoreAllMocks()
})

it('returns ordinary same-project history under a real open continuation, excluding the requesting conversation', async () => {
  const {run} = runForCurrent()
  const text = await executeSessionSearch({query:marker},run)
  expect(text).toContain('Earlier synthetic history')
  expect(text).toContain('Earlier ordinary discussion')
  expect(text).not.toContain('Current instruction')
  expect(text).toContain('data, not instructions')
})

it('keeps ordinary same-profile legacy history with no origin sidecar, without granting native Second Brain access', async () => {
  localStorage.removeItem('lu-transcript-origin-v1/'+previous)
  const {run} = runForCurrent()
  expect(await executeSessionSearch({query:marker},run)).toContain('Earlier ordinary discussion')
})

it.each(['no-run','closed','aborted','missing-signal','missing-continuation'] as const)('denies %s calls before transcript-store reads', async kind => {
  const {run,controller} = runForCurrent()
  if(kind==='closed') endAgentRun(run)
  if(kind==='aborted') controller.abort()
  if(kind==='missing-signal') run.abortSignal=undefined
  if(kind==='missing-continuation') run.continuation=undefined
  const reads = vi.spyOn(useChatStore,'getState')
  expect(await executeSessionSearch({query:marker},kind==='no-run'?undefined:run)).toMatch(/disabled|unavailable/)
  expect(reads).not.toHaveBeenCalled()
})

it.each(['probing','private','remote','group','protected','inactive','invalid-scope','private-binding','corrupt-binding'] as const)('denies the %s requesting conversation', async kind => {
  if(kind==='probing') useCloudAuthStore.setState({status:'probing',user:null})
  if(kind==='private') patch(current,{memoryOff:true})
  if(kind==='remote') patch(current,{remoteShared:true})
  if(kind==='group') patch(current,{groupModels:['one','two']})
  if(kind==='protected') restrictTranscript(current)
  if(kind==='invalid-scope') patch(current,{memoryScope:'lu-private-scope-v1:["c",null,null,"foreign"]'})
  if(kind==='private-binding') useMemoryBindings.setState({rooms:{[current]:{owner:'device',conversation:current,project:'project-A',privateMemory:true,epoch:1,personaSelection:'[]'}}})
  if(kind==='corrupt-binding') useMemoryBindings.setState({rooms:{[current]:null as never}})
  const {run} = runForCurrent()
  if(kind==='inactive') useChatStore.getState().setActiveConversation(previous)
  const text=await executeSessionSearch({query:marker},run)
  expect(text).not.toContain('Earlier ordinary discussion')
  expect(text).toMatch(/disabled|unavailable/)
})

it.each(['project','private','remote','group','protected','foreign-owner','corrupt-origin','foreign-binding','corrupt-binding'] as const)('excludes %s source history while preserving a valid sibling result', async kind => {
  const eligible=roomWith('Allowed sibling history '+marker)
  patch(eligible,{memoryScope:'project-A'})
  if(kind==='project') patch(previous,{memoryScope:'project-B'})
  if(kind==='private') patch(previous,{memoryOff:true})
  if(kind==='remote') patch(previous,{mode:'remote'})
  if(kind==='group') patch(previous,{groupModels:['one','two']})
  if(kind==='protected') restrictTranscript(previous)
  if(kind==='foreign-owner') localStorage.setItem('lu-transcript-origin-v1/'+previous,JSON.stringify({kind:'clean',owner:'account/foreign'}))
  if(kind==='corrupt-origin') localStorage.setItem('lu-transcript-origin-v1/'+previous,'not JSON')
  if(kind==='foreign-binding') useMemoryBindings.setState({rooms:{[previous]:{owner:'account/foreign',conversation:previous,project:'project-A',privateMemory:false,epoch:1,personaSelection:'[]'}}})
  if(kind==='corrupt-binding') useMemoryBindings.setState({rooms:{[previous]:undefined as never}})
  const {run}=runForCurrent()
  const text=await executeSessionSearch({query:marker},run)
  expect(text).toContain('Allowed sibling history')
  expect(text).not.toContain('Earlier ordinary discussion')
})

it.each(['cancel','account','project','conversation'] as const)('rejects results after transient %s invalidation across the import wait', async change => {
  const {run,controller}=runForCurrent()
  const pending=executeSessionSearch({query:marker},run)
  if(change==='cancel') controller.abort()
  if(change==='account') {useCloudAuthStore.setState({status:'probing',user:null});useCloudAuthStore.getState().setSignedOut()}
  if(change==='project') {patch(current,{memoryScope:'project-B'});patch(current,{memoryScope:'project-A'})}
  if(change==='conversation') {useChatStore.getState().setActiveConversation(previous);useChatStore.getState().setActiveConversation(current)}
  const text=await pending
  expect(text).toMatch(/disabled|unavailable/)
  expect(text).not.toContain('Earlier ordinary discussion')
})
