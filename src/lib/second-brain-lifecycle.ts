import { useChatStore } from '../stores/chatStore'
import { useCloudAuthStore } from '../stores/cloudAuthStore'
import { useAgentModeStore } from '../stores/agentModeStore'
import { useCodexStore } from '../stores/codexStore'
import { useModelStore } from '../stores/modelStore'
import { useProviderStore } from '../stores/providerStore'
import { useSettingsStore } from '../stores/settingsStore'
import { useMemoryBindings } from './memory-policy-session'
import { conversationMode } from './conversation-mode'

/** Revocation hints only. These renderer facts never choose native ownership,
 * profile, partition or grants and are never sent as account proof. */
export function secondBrainContext(sourceCurrent?: () => boolean) {
  const chat = useChatStore.getState(), id = chat.activeConversationId
  const conv = chat.conversations.find(c => c.id === id)
  const auth = useCloudAuthStore.getState(), settings = useSettingsStore.getState()
  const binding = id ? useMemoryBindings.getState().rooms[id] : undefined
  const agent = !!id && !!useAgentModeStore.getState().agentModeActive[id]
  const chatMode = useCodexStore.getState().chatMode
  const unsupported = chatMode !== 'lu' || !!conv && (conversationMode(conv) !== 'lu' || agent || !!conv.groupModels?.length || !!conv.remoteShared)
  const providers = Object.entries(useProviderStore.getState().providers).map(([name, config]) =>
    [name, !!config?.enabled, config && 'baseUrl' in config ? config.baseUrl : null])
  const sourceValid = sourceCurrent?.() ?? true
  return {
    key: JSON.stringify([auth.status, auth.user?.id ?? null, id, conv?.memoryScope ?? null, conv?.personaId ?? null,
      conv?.personaEnabled ?? false, conv?.mode ?? 'lu', chatMode, conv?.remoteShared ?? false, conv?.groupModels ?? null, agent,
      binding?.epoch ?? null, binding?.privateMemory ?? null, settings.activePersonaId, settings.settings.personasEnabled,
      useModelStore.getState().activeModel, providers, sourceValid]),
    blocked: binding?.privateMemory === true || unsupported || !sourceValid,
    reason: binding?.privateMemory === true ? 'Private Memory is active. Persistent Second Brain operations are unavailable.'
      : unsupported ? 'Second Brain is unavailable in Agent, Codex, group and shared chat modes.'
        : !sourceValid ? 'The selected chat source changed. Select it again before saving.' : '',
  }
}

export function watchSecondBrainContext(changed: () => void) {
  const stops = [useChatStore.subscribe(changed), useCloudAuthStore.subscribe(changed), useAgentModeStore.subscribe(changed), useCodexStore.subscribe(changed),
    useModelStore.subscribe(changed), useProviderStore.subscribe(changed), useSettingsStore.subscribe(changed), useMemoryBindings.subscribe(changed)]
  return () => stops.forEach(stop => stop())
}

let installedRevocation: (() => void) | undefined
/** Cooperative context changes can only revoke the independent native local
 * profile. No renderer owner/scope value is sent to native code. */
export function installProductionBrainRevocation() {
  if (installedRevocation) return
  let context = secondBrainContext().key
  const revoke = () => {
    void import('@tauri-apps/api/core').then(({ invoke }) => invoke('invalidate_second_brain_workspace')).catch(() => {})
  }
  const stop = watchSecondBrainContext(() => {
    const next = secondBrainContext().key
    if (next === context) return
    context = next
    revoke()
  })
  const close = () => { revoke(); stop(); installedRevocation = undefined }
  window.addEventListener('beforeunload', close, { once: true })
  installedRevocation = () => { window.removeEventListener('beforeunload', close); stop() }
}
