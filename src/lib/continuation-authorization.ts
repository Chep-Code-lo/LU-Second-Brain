import { toolRegistry } from '../api/mcp/tool-registry'
import { getOllamaBase, onOllamaDestinationChange } from '../api/backend'
import { useChatStore } from '../stores/chatStore'
import { useCloudAuthStore } from '../stores/cloudAuthStore'
import { useMemoryStore } from '../stores/memoryStore'
import { useModelStore } from '../stores/modelStore'
import { usePermissionStore } from '../stores/permissionStore'
import { useProviderStore } from '../stores/providerStore'
import { useSettingsStore } from '../stores/settingsStore'
import { useAgentModeStore } from '../stores/agentModeStore'
import { useCodexStore } from '../stores/codexStore'
import { ruleScope, useCommandRulesStore } from '../stores/commandRulesStore'
import { getProviderIdFromModel, openaiEntryOfModel } from '../api/providers/model-name'
import { turnCaps, onTurnCapsChange } from './remote-turn-caps'
import { useMemoryBindings } from './memory-policy-session'

function authority(roomId: string) {
  const chat = useChatStore.getState()
  const room = chat.conversations.find(c => c.id === roomId)
  const auth = useCloudAuthStore.getState()
  const owner = auth.status === 'signed-in' ? auth.user?.id : auth.status === 'signed-out' && !auth.user ? null : undefined
  const model = useModelStore.getState().activeModel
  if (!room || chat.activeConversationId !== roomId || owner === undefined || owner === '' || !model) return null
  const settings = useSettingsStore.getState()
  const providers = useProviderStore.getState()
  const agent = useAgentModeStore.getState()
  const workspace = agent.workspaces[roomId] ?? settings.settings.defaultWorkspace
  const rules = useCommandRulesStore.getState().rules
  const codex = useCodexStore.getState()
  function route(name: string) {
    const entry = openaiEntryOfModel(name)
    return entry ? providers.openaiEntries.find(e => e.entryId === entry) : providers.providers[getProviderIdFromModel(name)]
  }
  const architect = settings.settings.codexArchitectMode && settings.settings.codexArchitectModel
  const permissions = usePermissionStore.getState()
  const memory = useMemoryStore.getState()
  // Zustand replaces config objects on edit. Compare identity without serializing their contents.
  return [
    owner, auth.status, auth.offline, auth.access, model, room.model, room.memoryScope, room.memoryOff === true, room.personaId, room.personaEnabled,
    room.remoteShared, room.mode, settings.settings.codexCloudConfirmOptIn, settings.settings.codexConfirmShell,
    settings.settings.codexArchitectAllowCloud, settings.settings.codexArchitectModel, settings.settings.codexDefaultMode,
    settings.activePersonaId, settings.personas, settings.settings.personasEnabled,
    // The 3.1.3 injection controls are authority inputs too: a pending run
    // must not resume with memory selected before an off/configuration change.
    // Report/status updates deliberately do not invalidate the run.
    settings.settings.memoryCloudOptIn, memory.activeMemoryOwner, memory.memoryCollectionRevision,
    memory.settings, memory.pinnedMemoryIds,
    useMemoryBindings.getState().rooms[roomId], route(model), architect ? route(architect) : null,
    getProviderIdFromModel(model) === 'ollama' || (architect && getProviderIdFromModel(architect) === 'ollama') ? getOllamaBase() : null,
    workspace, agent.sandboxLevel, rules[ruleScope(workspace, roomId) ?? ''], turnCaps(roomId),
    codex.modeByConversation[roomId], codex.workingDirectory, settings.settings.codexReviewMode, settings.settings.codexArchitectMode,
    permissions.globalPermissions, permissions.conversationOverrides[roomId], permissions.perToolOverrides,
    permissions.modeScope, toolRegistry.externalRouteVersion,
  ]
}

export function captureContinuation(roomId: string) {
  const initial = authority(roomId)
  const controller = new AbortController()
  let live = true
  const current = () => {
    if (!live || !initial) return false
    const next = authority(roomId)
    return next !== null && initial.every((value,index) => value === next[index])
  }
  const checkIdentity = () => {
    if (!current()) throw new DOMException('Run authorization expired. Start a new instruction.', 'AbortError')
  }
  const check = () => { checkIdentity(); controller.signal.throwIfAborted() }
  const revoke = () => {
    live = false
    controller.abort()
  }
  const changed = () => { if (!current()) revoke() }
  const off = [useChatStore.subscribe(changed),useCloudAuthStore.subscribe(changed),useModelStore.subscribe(changed),
    usePermissionStore.subscribe(changed),useProviderStore.subscribe(changed),useSettingsStore.subscribe(changed),
    useAgentModeStore.subscribe(changed),useCodexStore.subscribe(changed),useCommandRulesStore.subscribe(changed),
    toolRegistry.onExternalRouteChange(changed),onTurnCapsChange(changed),useMemoryStore.subscribe(changed),useMemoryBindings.subscribe(changed),onOllamaDestinationChange(changed)]
  changed()
  return {
    current, check, checkIdentity, controller, revoke,
    guard<A extends unknown[], T>(operation: (...args: A) => Promise<T>) {
      return async (...args: A): Promise<T> => {
        check()
        const result = await operation(...args)
        check()
        return result
      }
    },
    async dispatch<T>(work: () => Promise<T>): Promise<T> {
      check()
      const result = await work()
      check()
      return result
    },
    close() { live = false; off.forEach(remove => remove()) },
  }
}

// A timer owns a separate subscription while its originating run unwinds. Clearing
// a queued pass releases it even when the callback never fires.
export class ContinuationTimers extends Map<string, ReturnType<typeof setTimeout>> {
  private readonly grants = new Map<string, ReturnType<typeof captureContinuation>>()
  override set(room: string, timer: ReturnType<typeof setTimeout>): this {
    this.delete(room)
    this.grants.set(room, captureContinuation(room))
    return super.set(room,timer)
  }
  mayFire(room: string): boolean { return this.grants.get(room)?.current() === true }
  override delete(room: string): boolean {
    const timer = this.get(room)
    if (timer !== undefined) clearTimeout(timer)
    this.grants.get(room)?.close()
    this.grants.delete(room)
    return super.delete(room)
  }
}
