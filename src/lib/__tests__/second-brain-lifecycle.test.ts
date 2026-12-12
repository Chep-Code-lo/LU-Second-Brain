import { beforeEach, expect, test } from 'vitest'
import { secondBrainContext, watchSecondBrainContext } from '../second-brain-lifecycle'
import { useChatStore } from '../../stores/chatStore'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { useMemoryBindings } from '../memory-policy-session'
import { useAgentModeStore } from '../../stores/agentModeStore'
import { useCodexStore } from '../../stores/codexStore'
import { useModelStore } from '../../stores/modelStore'
import { useProviderStore } from '../../stores/providerStore'
import type { Conversation } from '../../types/chat'

const chat: Conversation = { id: 'synthetic-chat', title: 'Synthetic', messages: [], model: 'synthetic-model', systemPrompt: '', mode: 'lu', createdAt: 1, updatedAt: 1 }
beforeEach(() => {
  useCloudAuthStore.setState({ status: 'signed-out', user: null })
  useChatStore.setState({ activeConversationId: chat.id, conversations: [{ ...chat }] })
  useMemoryBindings.setState({ rooms: {} }); useAgentModeStore.setState({ agentModeActive: {} }); useCodexStore.setState({ chatMode: 'lu' })
  useModelStore.setState({ activeModel: 'synthetic-model' })
})

test('real app account conversation project model and endpoint changes rotate revocation hints without providing native identity', () => {
  let previous = secondBrainContext().key
  const changed = () => { const next = secondBrainContext().key; expect(next).not.toBe(previous); previous = next }
  useCloudAuthStore.setState({ status: 'signed-in', user: { id: 'synthetic-account' } }); changed()
  useChatStore.setState({ conversations: [{ ...chat, memoryScope: 'new-project' }] }); changed()
  useModelStore.setState({ activeModel: 'different-model' }); changed()
  useProviderStore.setState(s => ({ providers: { ...s.providers, ollama: { ...s.providers.ollama, baseUrl: 'http://127.0.0.1:55555' } } })); changed()
  useChatStore.setState({ activeConversationId: null }); changed()
  // This boundary key is never used as an account grant or sent to native IPC.
  expect(secondBrainContext().blocked).toBe(false)
})

test('Private Memory and unsupported Agent Codex group/shared modes deny manual persistence surfaces', () => {
  useMemoryBindings.setState({ rooms: { [chat.id]: { owner: 'device', conversation: chat.id, privateMemory: true, epoch: 1, personaSelection: '' } } })
  expect(secondBrainContext().reason).toContain('Private Memory')
  useMemoryBindings.setState({ rooms: {} })
  useAgentModeStore.setState({ agentModeActive: { [chat.id]: true } }); expect(secondBrainContext().blocked).toBe(true)
  useAgentModeStore.setState({ agentModeActive: {} })
  useCodexStore.setState({ chatMode: 'codex' }); expect(secondBrainContext().blocked).toBe(true)
  useCodexStore.setState({ chatMode: 'lu' })
  for (const extra of [{ mode: 'codex' as const }, { groupModels: ['one', 'two'] }, { remoteShared: true }]) {
    useChatStore.setState({ conversations: [{ ...chat, ...extra }] }); expect(secondBrainContext().blocked).toBe(true)
  }
})

test('subscriptions observe A to B to A transitions and selected-source disappearance rather than only final equality', () => {
  const seen: string[] = [], stop = watchSecondBrainContext(() => { seen.push(secondBrainContext().key) })
  const start = secondBrainContext().key
  useChatStore.setState({ activeConversationId: null }); useChatStore.setState({ activeConversationId: chat.id })
  expect(seen).toHaveLength(2); expect(seen[0]).not.toBe(start); expect(seen[1]).toBe(start)
  expect(secondBrainContext(() => false).blocked).toBe(true)
  expect(secondBrainContext(() => false).reason).toContain('selected chat source changed')
  stop(); useChatStore.setState({ activeConversationId: null }); expect(seen).toHaveLength(2)
})
