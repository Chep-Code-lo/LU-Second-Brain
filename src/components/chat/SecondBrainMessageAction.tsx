import { useState } from 'react'
import type { Message } from '../../types/chat'
import { useChatStore } from '../../stores/chatStore'
import { useAgentModeStore } from '../../stores/agentModeStore'
import { secondBrainContext } from '../../lib/second-brain-lifecycle'
import { Modal } from '../ui/Modal'
import { SecondBrainPanel, type SelectedBrainQuote } from '../second-brain/SecondBrainPanel'

/** Only the explicit displayed message is copied. Never indexes chat history or
 * writes back to the conversation, legacy memory store or a provider payload. */
export function SecondBrainMessageAction({ message }: { message: Message }) {
  const [quote, setQuote] = useState<SelectedBrainQuote | null>(null)
  const [error, setError] = useState('')
  const active = useChatStore(s => s.activeConversationId)
  const mode = useChatStore(s => s.conversations.find(c => c.id === s.activeConversationId)?.mode)
  const shared = useChatStore(s => !!s.conversations.find(c => c.id === s.activeConversationId)?.remoteShared)
  const group = useChatStore(s => !!s.conversations.find(c => c.id === s.activeConversationId)?.groupModels?.length)
  const agent = useAgentModeStore(s => !!active && !!s.agentModeActive[active])
  if (!active || agent || shared || group || (mode !== undefined && mode !== 'lu') || !['user', 'assistant'].includes(message.role)) return null
  const select = async () => {
    const id = active, selected = message.content, key = secondBrainContext().key
    const current = () => {
      const state = useChatStore.getState(), conv = state.conversations.find(c => c.id === id)
      return state.activeConversationId === id && secondBrainContext().key === key && !secondBrainContext().blocked &&
        conv?.messages.some(m => m.id === message.id && m.content === selected && m.role === message.role) === true
    }
    if (!selected.trim() || selected.length > 32_000 || !current()) { setError('This source is unavailable or Private Memory is active.'); return }
    try {
      const bytes = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(selected))
      if (!current()) return
      const digest = Array.from(new Uint8Array(bytes), b => b.toString(16).padStart(2, '0')).join('')
      setQuote({ content: selected, title: (message.role === 'user' ? 'Remember: ' : 'Saved response: ') + selected.slice(0, 80),
        source: { conversationId: id, messageId: message.id, revision: 1, digest }, current })
      setError('')
    } catch { setError('Source digest is unavailable. No memory was saved.') }
  }
  return <>
    <button className="rounded px-1 py-1 text-xs text-gray-500 hover:underline" onClick={() => void select()}>{message.role === 'user' ? 'Remember this' : 'Save to Second Brain'}</button>
    {error && <span role="alert" className="text-xs">{error}</span>}
    <Modal open={!!quote} onClose={() => setQuote(null)} title="Save selected message to Second Brain" maxWidth="max-w-3xl">
      {quote && <SecondBrainPanel quote={quote} />}
    </Modal>
  </>
}
