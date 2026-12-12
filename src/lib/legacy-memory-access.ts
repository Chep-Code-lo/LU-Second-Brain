import { getOllamaBase, onOllamaDestinationChange } from '../api/backend'
import { getProviderIdFromModel, openaiEntryOfModel } from '../api/providers/model-name'
import { CLOUD_BASE } from '../api/cloud/config'
import { useChatStore } from '../stores/chatStore'
import { useCloudAuthStore } from '../stores/cloudAuthStore'
import { useMemoryStore, memoryMatchesScope } from '../stores/memoryStore'
import { useModelStore } from '../stores/modelStore'
import { useProviderStore } from '../stores/providerStore'
import { useSettingsStore } from '../stores/settingsStore'
import type { MemoryFile } from '../types/agent-mode'
import { captureMemoryAccess, readableEntry, useMemoryBindings, type MemoryAccess } from './memory-policy-session'
import { decodeScope, type MemoryContext, type MemoryOperation } from './memory-policy'
import { legacyRecordEligible, safeMemoryRecord } from './memory-ingestion'
import { canReuseTranscript } from './transcript-lineage'
import { plainChatSpeaker } from './chat-persona'
import { PHASE8B_MANUAL_FIRST } from './phase8b-build'

// This capability is exclusively for the pre-existing renderer memory store.
// It has no native command, window grant, repository handle or Second Brain
// client. A native protected capability must never be replaced with this one.
const issued = new WeakSet<object>()
const hasBinding = (id: string) => Object.prototype.hasOwnProperty.call(useMemoryBindings.getState().rooms, id)

function facts(id: string, model: string) {
  const chat = useChatStore.getState(), room = chat.conversations.find(c => c.id === id)
  const auth = useCloudAuthStore.getState(), memory = useMemoryStore.getState()
  const owner = auth.status === 'signed-out' && !auth.user && memory.activeMemoryOwner === null ? 'device'
    : auth.status === 'signed-in' && auth.user?.id && auth.user.id === memory.activeMemoryOwner ? 'account/' + auth.user.id : null
  if (!owner || !room || chat.activeConversationId !== id || room.memoryOff || room.groupModels?.length ||
      room.remoteShared || room.mode === 'remote' || !canReuseTranscript(room) ||
      hasBinding(id) || useModelStore.getState().activeModel !== model) return null
  if (room.memoryScope !== undefined && decodeScope(room.memoryScope)?.kind !== 'project') return null
  const settings = useSettingsStore.getState(), providers = useProviderStore.getState()
  const speaker = plainChatSpeaker(room, settings.personas, settings.activePersonaId, settings.settings.personasEnabled !== false)
  if (room.personaEnabled && settings.settings.personasEnabled !== false && !speaker) return null
  const providerId = getProviderIdFromModel(model), entry = openaiEntryOfModel(model)
  const route = entry ? providers.openaiEntries.find(p => p.entryId === entry) : providers.providers[providerId]
  if (!route?.enabled) return null
  const base = (providerId === 'ollama' ? getOllamaBase()
    : providerId === 'lu-cloud' ? `${CLOUD_BASE}/api/inference/v1` : route.baseUrl).replace(/\/+$/, '')
  let endpoint: string
  try {
    const url = new URL(base)
    if (!['http:', 'https:'].includes(url.protocol) || url.username || url.password || url.search || url.hash) return null
    endpoint = providerId === 'ollama' ? base + '/api/chat'
      : providerId === 'anthropic' ? base + (/\/v1$/i.test(base) ? '/messages' : '/v1/messages') : base + '/chat/completions'
  } catch { return null }
  const context: MemoryContext = { owner, conversation: id, project: room.memoryScope, persona: speaker?.id, privateMemory: false }
  return { context, endpoint, values: [owner, auth.status, auth.access, auth.offline, memory.activeMemoryOwner,
    memory.memoryCollectionRevision, memory.settings, memory.pinnedMemoryIds,
    room.model, room.memoryScope, room.memoryOff, room.personaId, room.personaEnabled,
    room.groupModels, room.remoteShared, room.mode, route, endpoint, settings.personas, settings.activePersonaId,
    settings.settings.personasEnabled, settings.settings.memoryCloudOptIn, settings.settings.appMode] }
}

export function captureLegacyMemoryAccess(id: string, model: string | null | undefined, signal?: AbortSignal) {
  if (PHASE8B_MANUAL_FIRST || !model || signal?.aborted) return null
  const initial = facts(id, model)
  if (!initial) return null
  const controller = new AbortController()
  const current = () => {
    if (controller.signal.aborted || signal?.aborted) return false
    const next = facts(id, model)
    return !!next && initial.values.every((value, index) => value === next.values[index])
  }
  const changed = () => { if (!current()) controller.abort() }
  const off = [useChatStore.subscribe(changed), useCloudAuthStore.subscribe(changed), useMemoryStore.subscribe(changed),
    useModelStore.subscribe(changed), useProviderStore.subscribe(changed), useSettingsStore.subscribe(changed),
    useMemoryBindings.subscribe(changed), onOllamaDestinationChange(changed)]
  const cancel = () => controller.abort()
  signal?.addEventListener('abort', cancel, { once: true })
  changed()
  const access = {
    kind: 'legacy-renderer' as const, context: initial.context, scope: initial.context.project,
    signal: controller.signal, current,
    allow: (operation: MemoryOperation, url = initial.endpoint) =>
      (operation === 'inject' || operation === 'extract') && current() && url === initial.endpoint,
    close() { controller.abort(); off.forEach(remove => remove()); signal?.removeEventListener('abort', cancel) },
  }
  issued.add(access)
  return access
}
export type LegacyMemoryAccess = NonNullable<ReturnType<typeof captureLegacyMemoryAccess>>
export type ChatMemoryAccess = MemoryAccess | LegacyMemoryAccess
export function isLegacyMemoryAccess(access: ChatMemoryAccess): access is LegacyMemoryAccess { return issued.has(access) }

/** An existing binding, including a private or stale one, never falls back. */
export function captureChatMemoryAccess(id: string, model: string | null | undefined, signal?: AbortSignal): ChatMemoryAccess | null {
  return hasBinding(id) ? captureMemoryAccess(id, model, signal) : captureLegacyMemoryAccess(id, model, signal)
}
export function chatMemoryEligible(access: ChatMemoryAccess, entry: MemoryFile): boolean {
  return access.current() && (isLegacyMemoryAccess(access)
    ? memoryMatchesScope(entry, access.scope) && !entry.sensitive && !entry.stale && !entry.supersededBy &&
      safeMemoryRecord(entry) && legacyRecordEligible(entry)
    : readableEntry(access.context, entry, 'retrieve'))
}
