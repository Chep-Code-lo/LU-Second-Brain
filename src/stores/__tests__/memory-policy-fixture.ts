import { useChatStore } from '../chatStore'
import { useCloudAuthStore } from '../cloudAuthStore'
import { readableEntry, roomMemoryContext, setRoomMemoryMode, settingsMemoryTransfer } from '../../lib/memory-policy-session'
import type { MemoryFile } from '../../types/agent-mode'

export const fixtureProject = 'fixture-project'
function bind(project: string) {
  if (useCloudAuthStore.getState().status !== 'signed-in') useCloudAuthStore.setState({status:'signed-out', user:null})
  const id = 'fixture-policy-room'
  useChatStore.setState({activeConversationId:id, conversations:[{id, model:'synthetic', title:'Test',systemPrompt:'',createdAt:1,updatedAt:1,
    memoryScope:project, personaEnabled:false, messages:[]}]})
  if (!setRoomMemoryMode(id,false)) throw new Error('Fixture has no trusted owner or scope')
  return roomMemoryContext(id)!
}
export function readOptions(project = fixtureProject) {
  const context = bind(project)
  return { eligible: (e: MemoryFile) => roomMemoryContext(context.conversation) === context && readableEntry(context,e,'retrieve') }
}
export function transfer(operation: 'import' | 'export', project = fixtureProject) {
  bind(project)
  const authorization = settingsMemoryTransfer(operation)
  if (!authorization) throw new Error('Fixture transfer denied')
  return authorization
}
export function fileEnvelope(entries: unknown[], project = fixtureProject) {
  return JSON.stringify({version:1, owner:'device', scope:project, entries})
}
