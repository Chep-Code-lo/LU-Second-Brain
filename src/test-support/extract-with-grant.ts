import { useChatStore } from '../stores/chatStore'
import { useModelStore } from '../stores/modelStore'
import { captureMemoryAccess, roomMemoryContext, setRoomMemoryMode } from '../lib/memory-policy-session'
import { extractMemoriesFromPair } from '../hooks/useMemory'

// Synthetic app gesture. The project is fixed by the fixture, never taken from extraction options.
export async function extractInFixtureRoom(...[question, answer, room, options]: Parameters<typeof extractMemoriesFromPair>) {
  const chat = useChatStore.getState()
  if (chat.activeConversationId !== room || !roomMemoryContext(room)) {
    useChatStore.setState({activeConversationId:room, conversations:[{
      id:room,title:'Synthetic chat',model:'fixture',systemPrompt:'',messages:[],
      memoryScope:'A',personaEnabled:false,createdAt:1,updatedAt:1,
    }]})
    if (!setRoomMemoryMode(room,false)) throw new Error('Synthetic room could not be bound')
  }
  const access = captureMemoryAccess(room,useModelStore.getState().activeModel)
  try { await extractMemoriesFromPair(question,answer,room,{...options,access}) }
  finally { access?.close() }
}
