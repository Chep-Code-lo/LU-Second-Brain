import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { installBrowserStorageFixture } from '../../test-support/browser-storage'
installBrowserStorageFixture()
const fixture=vi.hoisted(()=>({values:new Map<string,string>(),wrote:null as null|((key:string,value:string)=>void)}))
vi.mock('../idbStorage',()=>({idbStorage:{getItem:(key:string)=>fixture.values.get(key)??null},hasFailedRead:()=>false,onIdbWrite:(fn:(key:string,value:string)=>void)=>{fixture.wrote=fn}}))
vi.mock('../../api/backend',()=>({backendCall:vi.fn(async()=>{})}))
import { collectStoreSnapshot } from '../store-backup'
import { restrictTranscript } from '../transcript-lineage'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
beforeEach(()=>{fixture.values.clear();useCloudAuthStore.getState().setSignedOut()})
afterEach(()=>vi.restoreAllMocks())
it('keeps ordinary settings and text history but omits memory, RAG and unlisted data',async()=>{
  const chats=JSON.stringify({state:{conversations:[{id:'ordinary',messages:[{role:'user',content:'Synthetic ordinary hello'}]}]}})
  fixture.values.set('chat-conversations',chats);fixture.wrote?.('chat-conversations',chats)
  fixture.values.set('locally-uncensored-memory',JSON.stringify({state:{entries:[{content:'PROTECTED_MEMORY_CANARY'}]}}))
  localStorage.setItem('rag-store','PROTECTED_RAG_CANARY')
  localStorage.setItem('second-brain-repository','PROTECTED_REPOSITORY_CANARY')
  localStorage.setItem('chat-settings',JSON.stringify({state:{settings:{theme:'light',apiKey:'SYNTHETIC_CREDENTIAL'}}}))
  const snapshot=await collectStoreSnapshot()
  expect(snapshot['chat-conversations']).toBe(chats)
  expect(snapshot['chat-settings']).toContain('light')
  expect(JSON.stringify(snapshot)).not.toMatch(/PROTECTED_|SYNTHETIC_CREDENTIAL/)
  expect(snapshot).not.toHaveProperty('locally-uncensored-memory')
  expect(snapshot).not.toHaveProperty('rag-store')
  expect(snapshot).not.toHaveProperty('second-brain-repository')
})
it('holds an entire protected chat snapshot instead of silently dropping a restricted room',async()=>{
  const chats=JSON.stringify({state:{conversations:[{id:'restricted',messages:[{role:'assistant',content:'PROTECTED_TRANSCRIPT_CANARY'}]}]}})
  fixture.values.set('chat-conversations',chats);fixture.wrote?.('chat-conversations',chats)
  expect(restrictTranscript('restricted')).toBe(true)
  const snapshot=await collectStoreSnapshot()
  expect(snapshot).not.toHaveProperty('chat-conversations')
  expect(JSON.stringify(snapshot)).not.toContain('PROTECTED_TRANSCRIPT_CANARY')
})
