// @vitest-environment jsdom
import { useCloudAuthStore } from '../../../stores/cloudAuthStore'
import { expect, it, vi } from 'vitest'
import { createRemoteClientStore } from '../remoteClientStore'
import { restrictTranscript } from '../../../lib/transcript-lineage'

it('denies attachment and unknown paired history before a transport can be chosen', async () => {
  useCloudAuthStore.setState({status:'signed-out',user:null})
  const transport=vi.fn(async () => { throw new Error('Unexpected dispatch') })
  const remote=createRemoteClientStore({fetch:transport,storage:{getItem:()=>null,setItem:()=>{},removeItem:()=>{}}})
  await remote.ready
  const state=remote.useStore.getState()
  const id=state.newChat()
  expect(await state.sendMessage('sample')).toBe('not-connected')
  expect(await state.sendMessage('sample',{images:[{data:'YQ==',thumb:'',mimeType:'image/png'}]})).toBe('protected-transcript')
  restrictTranscript('paired/'+id)
  expect(await state.sendMessage('sample')).toBe('protected-transcript')
  expect(remote.useStore.getState().chats.find(c=>c.id===id)?.messages).toEqual([])
  expect(transport).not.toHaveBeenCalled()
})
