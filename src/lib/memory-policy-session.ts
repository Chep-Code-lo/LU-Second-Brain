import { plainChatSpeaker } from './chat-persona'
import { useSettingsStore } from '../stores/settingsStore'
import { create } from 'zustand'
import { persist } from 'zustand/middleware'
import { safeJSONStorage } from './storage-quota'
import { useChatStore } from '../stores/chatStore'
import { useMemoryStore } from '../stores/memoryStore'
import { useCloudAuthStore } from '../stores/cloudAuthStore'
import { useProviderStore } from '../stores/providerStore'
import { useModelStore } from '../stores/modelStore'
import { decodeScope, permitsMemory, scopeKey, writeScope, type MemoryContext, type MemoryOperation } from './memory-policy'
import type { MemoryFile } from '../types/agent-mode'
import { rendererMemoryClass, safeMemoryRecord } from './memory-ingestion'
import { canReuseTranscript } from './transcript-lineage'
import { PHASE8B_MANUAL_FIRST } from './phase8b-build'

type Binding = MemoryContext & { epoch: number; personaSelection: string }
interface Bindings { rooms: Record<string, Binding> }
// Grants are separate from imported/exported chat messages, project labels and model-controlled fields.
export const useMemoryBindings = create<Bindings>()(persist(() => ({ rooms: {} }), {
  name: 'lu-memory-policy-bindings-v1', storage: safeJSONStorage(),
}))

function owner(): string | null {
  const auth = useCloudAuthStore.getState()
  const selected = useMemoryStore.getState().activeMemoryOwner
  if (auth.status === 'probing') return null
  if (selected === null) return auth.status === 'signed-out' ? 'device' : null
  return auth.status === 'signed-in' && selected && auth.user?.id === selected ? 'account/' + selected : null
}
function room(id: string) { return useChatStore.getState().conversations.find(c => c.id === id) }
function roomFacts(id: string) {
  const c = room(id)
  if (!c || c.groupModels?.length || c.remoteShared || c.mode === 'remote') return null
  if (c.memoryScope !== undefined && decodeScope(c.memoryScope)?.kind !== 'project') return null
  const { personas, activePersonaId, settings } = useSettingsStore.getState()
  const speaker = plainChatSpeaker(c, personas, activePersonaId, settings.personasEnabled !== false)
  if (c.personaEnabled && settings.personasEnabled !== false && !speaker) return null
  return { project: c.memoryScope, persona: speaker?.id,
    personaSelection: JSON.stringify([c.personaEnabled ?? false, c.personaId ?? null, settings.personasEnabled !== false]) }
}
/** Settings gesture. Never registered in the model settings catalog or memory tool. */
export function setRoomMemoryMode(id: string, privateMemory: boolean): boolean {
  const o = owner(), facts = roomFacts(id)
  if (!o || !facts || useChatStore.getState().activeConversationId !== id) return false
  useMemoryBindings.setState(s => ({ rooms: { ...s.rooms, [id]: {
    ...facts, owner: o, conversation: id, privateMemory, epoch: (s.rooms[id]?.epoch ?? 0) + 1,
  } } }))
  return true
}
export function roomMemoryContext(id: string | null | undefined): Binding | null {
  if (!id || useChatStore.getState().activeConversationId !== id) return null
  const binding = useMemoryBindings.getState().rooms[id]
  const facts = roomFacts(id)
  if (!binding || !facts || binding.conversation !== id || binding.owner !== owner() ||
    facts.project !== binding.project || facts.persona !== binding.persona || facts.personaSelection !== binding.personaSelection) return null
  return binding
}
// A user-selected document may be journaled on a signed-out device without enabling
// long-term memory. An existing binding (including a stale one) never falls back.
export function documentRoomIdentity() {
  const id = useChatStore.getState().activeConversationId
  const principal = owner()
  if (!id || !principal) return null
  const facts = roomFacts(id)
  if (!facts) return null
  const binding = roomMemoryContext(id)
  if (!binding && (Object.prototype.hasOwnProperty.call(useMemoryBindings.getState().rooms, id) || principal !== 'device')) return null
  if (binding?.privateMemory) return null
  return { id, key: JSON.stringify([principal, facts.project ?? null, facts.persona ?? null, id]), epoch: binding?.epoch ?? 0, selection:facts.personaSelection }
}

export function watchDocumentRoom(changed: () => void) {
  const off = [useChatStore.subscribe(changed), useCloudAuthStore.subscribe(changed),
    useMemoryStore.subscribe(changed), useMemoryBindings.subscribe(changed), useSettingsStore.subscribe(changed)]
  return () => off.forEach(fn => fn())
}
export function captureDocumentRoom(id: string) {
  const room = documentRoomIdentity()
  if (!room || room.id !== id) return null
  let valid = true
  const current = () => {
    const now = documentRoomIdentity()
    return valid && now?.key === room.key && now.epoch === room.epoch && now.selection === room.selection
  }
  const close = watchDocumentRoom(() => { if (!current()) valid = false })
  return { key: room.key, current, close }
}
export function bindDocumentSource(id: string, key: string): boolean {
  try {
    const name = 'lu-document-origin-v1/' + id
    if (documentRoomIdentity()?.key !== key) return false
    const existing = localStorage.getItem(name)
    if (existing !== null && existing !== key) return false
    localStorage.setItem(name, key)
    return localStorage.getItem(name) === key
  } catch { return false }
}
export function forgetDocumentSource(id: string, key: string): boolean {
  if (documentRoomIdentity()?.key !== key || !currentDocumentSource(id,key)) return false
  try {
    localStorage.setItem('lu-document-origin-v1/' + id, 'deleted/' + key)
    return documentSourceDeleted(id,key)
  } catch { return false }
}
export function documentSourceDeleted(id: string, key: string): boolean {
  try { return localStorage.getItem('lu-document-origin-v1/' + id) === 'deleted/' + key } catch { return true }
}
export function currentDocumentSource(id: string, key: string): boolean {
  try { return localStorage.getItem('lu-document-origin-v1/' + id) === key } catch { return false }
}
export function managedMemoryEndpoint(model: string | null | undefined): string | null {
  if (!model || !/^openai::[^:]+$/.test(model)) return null
  const cfg = useProviderStore.getState().providers.openai
  if (!cfg?.enabled || cfg.managed !== true || !/^http:\/\/127\.0\.0\.1:\d{1,5}\/v1\/?$/.test(cfg.baseUrl)) return null
  return cfg.baseUrl.replace(/\/$/, '') + '/chat/completions'
}
export function readableEntry(context: MemoryContext, entry: MemoryFile, op: 'read' | 'search' | 'retrieve' | 'update' | 'delete'): boolean {
  if (!entry || !Array.isArray(entry.tags) || rendererMemoryClass(entry) === 'unknown') return false
  const scope = decodeScope(entry.scope)
  return !!scope && (op === 'delete' || op === 'update' || !entry.tags.includes('needs-review') || !!entry.confirmedAt) && !entry.stale && !entry.supersededBy && !entry.sensitive && safeMemoryRecord(entry) &&
    permitsMemory(context, op, { owner: context.owner, scope })
}
export function captureMemoryAccess(id: string | null | undefined, model: string | null | undefined, signal?: AbortSignal) {
  if (PHASE8B_MANUAL_FIRST) return null
  const context = roomMemoryContext(id)
  const endpoint = managedMemoryEndpoint(model)
  if (!context || context.privateMemory !== false || !endpoint || signal?.aborted) return null
  const initialAuth = useCloudAuthStore.getState()
  const revision = useMemoryStore.getState().memoryCollectionRevision
  const controller = new AbortController()
  const current = () => !controller.signal.aborted && !signal?.aborted && roomMemoryContext(id) === context &&
    useCloudAuthStore.getState().status === initialAuth.status && useCloudAuthStore.getState().user?.id === initialAuth.user?.id &&
    useMemoryStore.getState().memoryCollectionRevision === revision && managedMemoryEndpoint(model) === endpoint &&
    useModelStore.getState().activeModel === model
  if (!current()) return null
  const changed = () => { if (!current()) controller.abort() }
  const abort = () => controller.abort()
  const off = [useChatStore.subscribe(changed), useMemoryBindings.subscribe(changed), useMemoryStore.subscribe(changed),
    useSettingsStore.subscribe(changed), useProviderStore.subscribe(changed), useModelStore.subscribe(changed), useCloudAuthStore.subscribe(changed)]
  signal?.addEventListener('abort', abort, { once: true })
  const close = () => {
    controller.abort()
    off.forEach(fn => fn())
    signal?.removeEventListener('abort', abort)
  }
  const allow = (op: MemoryOperation, url = endpoint) => current() && url === endpoint &&
    permitsMemory(context, op, { owner: context.owner, scope: writeScope(context) },
      { kind: 'model', managedLocal: true, url })
  return { context, current, allow, signal: controller.signal, close }
}
export type MemoryAccess = NonNullable<ReturnType<typeof captureMemoryAccess>>

/** Gesture in desktop Memory settings. Raw file fields cannot create a transfer. */
export function settingsMemoryTransfer(operation: 'import' | 'export') {
  const id = useChatStore.getState().activeConversationId
  const context = roomMemoryContext(id)
  if (!context || context.privateMemory) return undefined
  const scope = writeScope(context)
  const revision = useMemoryStore.getState().memoryCollectionRevision
  const current = () => roomMemoryContext(id) === context && useMemoryStore.getState().memoryCollectionRevision === revision &&
    permitsMemory(context, operation, { owner: context.owner, scope }, { kind: operation === 'export' ? 'local-file' : 'device' })
  return { operation, owner: context.owner, scope: scopeKey(scope), current }
}

type SettingsMemoryTransfer = NonNullable<ReturnType<typeof settingsMemoryTransfer>>
type SettingsMemoryTransferChoice =
  | { kind: 'scoped'; operation: 'import' | 'export'; transfer: SettingsMemoryTransfer; scope?: string; current(): boolean; close(): void }
  | { kind: 'legacy'; operation: 'import' | 'export'; scope: undefined; current(): boolean; close(): void }
  | { kind: 'denied'; current(): false; close(): void }
  | { kind: 'error'; current(): false; close(): void }

/**
 * A missing scoped result is not permission to export the legacy collection.
 * Only the explicit unbound, ordinary-renderer branch can select that route.
 * This choice has no native Second Brain capability or repository client.
 * Event handlers retain a watched choice across asynchronous file reads;
 * render-only callers use the default snapshot without subscriptions.
 */
export function settingsMemoryTransferChoice(operation: 'import' | 'export', watch = false, signal?: AbortSignal): SettingsMemoryTransferChoice {
  const unavailable = (kind: 'denied' | 'error'): SettingsMemoryTransferChoice => kind === 'denied'
    ? { kind: 'denied', current: () => false, close() {} } : { kind: 'error', current: () => false, close() {} }
  try {
    const id = useChatStore.getState().activeConversationId
    const selectedRoom = id ? room(id) : undefined
    const principal = owner()
    const auth = useCloudAuthStore.getState()
    if (PHASE8B_MANUAL_FIRST || !id || !selectedRoom || !principal || signal?.aborted ||
        (auth.status === 'signed-out' && !!auth.user) || selectedRoom.memoryOff || !roomFacts(id) || !canReuseTranscript(selectedRoom)) return unavailable('denied')
    const bindings = useMemoryBindings.getState().rooms
    const hasBinding = Object.prototype.hasOwnProperty.call(bindings, id)
    const transfer = hasBinding ? settingsMemoryTransfer(operation) : undefined
    if (hasBinding && (!transfer || !transfer.current())) return unavailable('denied')
    const initialFacts = roomFacts(id)!
    const initialBinding = bindings[id]
    const revision = useMemoryStore.getState().memoryCollectionRevision
    const collectionOwner = useMemoryStore.getState().activeMemoryOwner
    let valid = true
    const current = () => {
      if (!valid || signal?.aborted) return false
      const next = room(id), facts = roomFacts(id)
      const same = useChatStore.getState().activeConversationId === id && owner() === principal &&
        useCloudAuthStore.getState().status === auth.status && useCloudAuthStore.getState().user?.id === auth.user?.id &&
        useMemoryStore.getState().memoryCollectionRevision === revision && useMemoryStore.getState().activeMemoryOwner === collectionOwner &&
        Object.prototype.hasOwnProperty.call(useMemoryBindings.getState().rooms, id) === hasBinding &&
        useMemoryBindings.getState().rooms[id] === initialBinding && !!next && !next.memoryOff && canReuseTranscript(next) &&
        !!facts && facts.project === initialFacts.project && facts.persona === initialFacts.persona && facts.personaSelection === initialFacts.personaSelection &&
        (!transfer || transfer.current())
      if (!same) valid = false
      return valid
    }
    const changed = () => { current() }
    const off = watch ? [useChatStore.subscribe(changed), useCloudAuthStore.subscribe(changed), useMemoryStore.subscribe(changed),
      useMemoryBindings.subscribe(changed), useSettingsStore.subscribe(changed)] : []
    const cancel = () => { valid = false }
    signal?.addEventListener('abort', cancel, { once: true })
    const close = () => { valid = false; off.forEach(remove => remove()); signal?.removeEventListener('abort', cancel) }
    return transfer ? { kind: 'scoped', operation, transfer, scope: transfer.scope, current, close }
      : { kind: 'legacy', operation, scope: undefined, current, close }
  } catch { return unavailable('error') }
}

export type SettingsMemoryExportResult =
  | { status: 'success'; kind: 'scoped' | 'legacy'; text: string }
  | { status: 'denied' | 'error' }

/** Do not use a missing/empty scoped export as a request for legacy fallback. */
export function exportSettingsMemory(format: 'md' | 'json', choice?: SettingsMemoryTransferChoice): SettingsMemoryExportResult {
  // An omitted choice starts this explicit settings gesture. A supplied but
  // missing choice is a prior denial, not permission to capture another one.
  if (arguments.length > 1 && !choice) return { status: 'denied' }
  const selected = choice ?? settingsMemoryTransferChoice('export', true)
  const execute = (): SettingsMemoryExportResult => {
    try {
      if (selected.kind === 'error') return { status: 'error' }
      if (selected.kind === 'denied' || selected.operation !== 'export' || !selected.current()) return { status: 'denied' }
      const store = useMemoryStore.getState()
      const exportFile = format === 'md' ? store.exportAsMarkdown : store.exportAsJSON
      const text = selected.kind === 'scoped' ? exportFile(selected.transfer) : exportFile()
      if (!selected.current()) return { status: 'denied' }
      return typeof text !== 'string' ? { status: 'error' } : text ? { status: 'success', kind: selected.kind, text } : { status: 'denied' }
    } catch { return { status: 'error' } }
  }
  const result = execute()
  try { selected.close() } catch { return { status: 'error' } }
  return result
}
