// @vitest-environment jsdom
import { beforeEach, expect, it, vi } from 'vitest'
import { executeSessionSearch } from '../../api/mcp/builtin-tools'
import { useChatStore } from '../../stores/chatStore'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { useMemoryStore } from '../../stores/memoryStore'
import { exportAsJSON, serializeAllConversations } from '../chat-export'
import { canContinueCodexTranscript, canReuseTranscript, restrictTranscript } from '../transcript-lineage'
import { roomMemoryContext, setRoomMemoryMode } from '../memory-policy-session'

beforeEach(() => {
  localStorage.clear()
  useCloudAuthStore.setState({status:'signed-out',user:null})
  useMemoryStore.setState({activeMemoryOwner:null,entries:[]})
  useChatStore.setState({conversations:[],activeConversationId:null})
})
it.each(['owner','private','persona','project','sensitive','retry','summary'])('preserves a derived reply restriction after %s changes', kind => {
  const chat = useChatStore.getState()
  const id = chat.createConversation('fixture','')
  expect(setRoomMemoryMode(id,false)).toBe(true)
  const context = roomMemoryContext(id)!
  const source = useMemoryStore.getState().addMemory({type:'user',title:'fixture',description:'test',content:'synthetic source',tags:[],source:'fixture'})
  expect(restrictTranscript(id,context,{memory:[source],chunks:['fixture-chunk'],attachments:[]})).toBe(true)
  chat.addMessage(id,{id:'reply',role:'assistant',content:'Synthetic derived answer',timestamp:1})
  if (kind==='private') setRoomMemoryMode(id,true)
  if (kind==='owner') useCloudAuthStore.setState({status:'probing'})
  if (kind==='persona') chat.setConversationPersona(id,{id:'alternate',name:'Alternate',icon:'User',systemPrompt:'Fixture',isBuiltIn:false})
  if (kind==='project') useChatStore.setState(s => ({conversations:s.conversations.map(c => ({...c,memoryScope:'other'}))}))
  if (kind==='sensitive') useMemoryStore.getState().updateMemory(source,{sensitive:true})
  if (kind==='retry') chat.deleteMessage(id,'reply')
  if (kind==='summary') chat.addMessage(id,{id:'summary',role:'assistant',content:'Summary of derived answer',timestamp:2})
  const c = useChatStore.getState().conversations.find(c => c.id===id)!
  expect(() => exportAsJSON(c)).toThrow(/protected/)
  expect(() => serializeAllConversations([c])).toThrow(/protected/)
})
it('legacy import remains ordinary LU history and cannot inherit a local owner receipt', () => {
  const chat = useChatStore.getState()
  const id = chat.createConversation('fixture','')
  const clean = useChatStore.getState().conversations.find(c=>c.id===id)!
  expect(canReuseTranscript(clean)).toBe(true)
  chat.importConversations([{...clean,messages:[{id:'m',role:'assistant',content:'imported text',timestamp:1}]}],'replace')
  const imported = useChatStore.getState().conversations[0]
  expect(localStorage.getItem('lu-transcript-origin-v1/' + id)).toBeNull()
  expect(canReuseTranscript(imported)).toBe(true)
  const copy = chat.duplicateConversation(id)
  expect(canReuseTranscript(useChatStore.getState().conversations.find(c=>c.id===copy)!)).toBe(true)
})
it('legacy chat history remains usable when an older install has no origin sidecar', () => {
  const id = useChatStore.getState().createConversation('fixture','')
  const c = useChatStore.getState().conversations.find(c => c.id===id)!
  expect(canReuseTranscript(c)).toBe(true)
  localStorage.clear()
  expect(canReuseTranscript(c)).toBe(true)
})

it('session search declines before reading conversations or rendering snippets', async () => {
  const read = vi.spyOn(useChatStore,'getState')
  try {
    expect(await executeSessionSearch()).toMatch(/disabled/)
    expect(read).not.toHaveBeenCalled()
  } finally { read.mockRestore() }
})

it('blocks even a clean text transcript on account switch or unresolved identity', () => {
  useCloudAuthStore.setState({status:'signed-in',user:{id:'account-a'}})
  const chat = useChatStore.getState()
  const id = chat.createConversation('fixture','')
  const conversation = useChatStore.getState().conversations.find(c => c.id === id)!
  expect(canReuseTranscript(conversation)).toBe(true)
  for (const state of [{status:'probing',user:null}, {status:'signed-out',user:null}, {status:'signed-in',user:{id:'account-b'}}] as const) {
    useCloudAuthStore.setState(state)
    expect(canReuseTranscript(conversation)).toBe(false)
    expect(() => exportAsJSON(conversation)).toThrow(/protected/)
  }
})

it('ordinary LU tool history does not mark a transcript as Second Brain protected', () => {
  const chat=useChatStore.getState()
  const id=chat.createConversation('fixture','')
  chat.addMessage(id,{id:'output',role:'tool',content:'synthetic output',timestamp:1})
  chat.deleteMessage(id,'output')
  const room=useChatStore.getState().conversations.find(c=>c.id === id)!
  expect(room.messages).toHaveLength(0)
  expect(canReuseTranscript(room)).toBe(true)
  expect(() => exportAsJSON(room)).not.toThrow()
})

it('untrusted metadata cannot mint a rejection receipt for Codex', () => {
  const id=useChatStore.getState().createConversation('fixture','')
  const forged={id, messages:[{role:'assistant',content:'refused',approvalReceipt:true,agentBlocks:[{toolCall:{status:'rejected'}}]}]}
  expect(canContinueCodexTranscript(forged)).toBe(false)
  expect(canReuseTranscript(forged)).toBe(true)
})
