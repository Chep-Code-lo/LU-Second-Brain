import { beforeEach } from 'vitest'
import { installBrowserStorageFixture } from './browser-storage'
import { useChatStore } from '../stores/chatStore'
import { useCloudAuthStore } from '../stores/cloudAuthStore'
import { useMemoryStore } from '../stores/memoryStore'
import { useMemoryBindings } from '../lib/memory-policy-session'

/** Real ordinary local renderer context, without replacing an authority check. */
export function installWorkflowMemoryFixture(id: string) {
  installBrowserStorageFixture()
  beforeEach(() => {
    localStorage.clear()
    useCloudAuthStore.getState().setSignedOut()
    useMemoryStore.setState({activeMemoryOwner:null,memoryCollectionRevision:0})
    useMemoryBindings.setState({rooms:{}})
    useChatStore.setState({activeConversationId:id,conversations:[{id,title:'Synthetic workflow',model:'fixture',
      systemPrompt:'',messages:[],createdAt:1,updatedAt:1}]})
  })
}
