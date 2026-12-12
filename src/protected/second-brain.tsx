import '../index.css'
import { Component, type ReactNode } from 'react'
import { createRoot } from 'react-dom/client'
import { SecondBrainWorkspace, type BrainContextLifecycle, type SelectedBrainQuote } from '../components/second-brain/SecondBrainWorkspace'
import { invoke } from '@tauri-apps/api/core'

// Renderer lifetime is only a revocation hint. Native process, browser, window
// generation and human approval control all repository access.
const lifetime = crypto.randomUUID()
let live = true
const lifecycle: BrainContextLifecycle = {
  current: sourceCurrent => {
    const blocked = !live || (sourceCurrent !== undefined && !sourceCurrent())
    return { key: lifetime + (blocked ? ':closed' : ''), blocked, reason: blocked ? 'This workspace context has ended.' : '' }
  },
  watch(changed) {
    const close = () => { live = false; changed() }
    window.addEventListener('pagehide', close)
    window.addEventListener('beforeunload', close)
    return () => { window.removeEventListener('pagehide', close); window.removeEventListener('beforeunload', close) }
  },
}
async function receiveDraft(): Promise<SelectedBrainQuote | null> {
  const raw: unknown = await invoke('second_brain_draft')
  if (raw === null) return null
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) throw new Error('Invalid selected quote')
  const draft = raw as Record<string, unknown>
  const text = (value: unknown, limit: number) => {
    if (typeof value !== 'string' || value.length === 0 || value.length > limit || value.includes('\0')) throw new Error('Invalid selected quote')
    return value
  }
  if (!draft.source || typeof draft.source !== 'object' || Array.isArray(draft.source)) throw new Error('Invalid selected citation')
  const source = draft.source as Record<string, unknown>
  if (!Number.isSafeInteger(source.revision) || Number(source.revision) <= 0 || typeof source.digest !== 'string' || !/^[a-f0-9]{64}$/.test(source.digest)) throw new Error('Invalid selected citation')
  return {
    title: text(draft.title, 400), content: text(draft.content, 200_000), current: () => live,
    source: { conversationId: text(source.conversationId, 160), messageId: text(source.messageId, 160), revision: Number(source.revision), digest: source.digest },
  }
}
class ProtectedBoundary extends Component<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false }
  static getDerivedStateFromError() { return { failed: true } }
  render() {
    if (this.state.failed) return <p role="alert">The workspace could not render. Close this window and open it again.</p>
    return this.props.children
  }
}
const root = document.getElementById('root')
if (!root) throw new Error('Protected workspace root is unavailable')
createRoot(root).render(<ProtectedBoundary>
  <main className="h-full min-h-0 overflow-auto bg-white p-5 text-gray-900 dark:bg-[#171717] dark:text-gray-100">
    <div className="mx-auto max-w-5xl space-y-4">
      <h1 className="text-xl font-semibold">Second Brain</h1>
      <SecondBrainWorkspace lifecycle={lifecycle} receiveDraft={receiveDraft} />
    </div>
  </main>
</ProtectedBoundary>)
