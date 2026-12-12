import { useEffect, useRef, useState } from 'react'
import type { SecondBrainClient } from '../../lib/second-brain-client'
import { MANUAL_FIRST_C } from '../../lib/manual-first-build'
import { PHASE8B_MANUAL_FIRST } from '../../lib/phase8b-build'
import { secondBrainContext, watchSecondBrainContext } from '../../lib/second-brain-lifecycle'
import { SecondBrainWorkspace, type SelectedBrainQuote } from './SecondBrainWorkspace'

export type { SelectedBrainQuote } from './SecondBrainWorkspace'
const ordinaryLifecycle = { current: secondBrainContext, watch: watchSecondBrainContext }

function ProductionWorkspaceLauncher({ quote }: { quote?: SelectedBrainQuote }) {
  const lifetime = useRef(0)
  const [busy, setBusy] = useState(false)
  const [notice, setNotice] = useState('Ordinary Chat uses your configured provider. Open Protected Local Chat for encrypted conversations and reviewed project knowledge on the local model.')
  const [blocked, setBlocked] = useState(() => secondBrainContext(quote?.current).blocked)
  useEffect(() => {
    lifetime.current++
    let key = secondBrainContext(quote?.current).key
    const stop = watchSecondBrainContext(() => {
      const next = secondBrainContext(quote?.current)
      setBlocked(next.blocked)
      if (next.key === key) return
      lifetime.current++
      key = next.key
      void import('@tauri-apps/api/core').then(({ invoke }) => invoke('invalidate_second_brain_workspace')).catch(() => {})
    })
    return () => { lifetime.current++; stop() }
  }, [quote])
  return <section aria-label="Second Brain">
    <p role="status">{notice}</p>
    <button disabled={busy || blocked} onClick={async () => {
      setBusy(true)
      const epoch = lifetime.current
      const context = secondBrainContext(quote?.current)
      const current = () => epoch === lifetime.current &&
        context.key === secondBrainContext(quote?.current).key && !secondBrainContext(quote?.current).blocked
      try {
        if (!current()) throw new Error('Selected quote or app context is no longer current')
        const draft = quote ? { title: quote.title, content: quote.content, source: { ...quote.source } } : undefined
        const { invoke } = await import('@tauri-apps/api/core')
        if (!current()) throw new Error('Selected quote or app context is no longer current')
        await invoke('open_second_brain_workspace', { draft })
        if (!current()) {
          await invoke('invalidate_second_brain_workspace')
          throw new Error('Selected quote context changed')
        }
        setNotice('Second Brain opened. Native approval controls access in that window.')
      } catch { setNotice('Second Brain could not open. Native access was not granted.') }
      finally { setBusy(false) }
    }}>Open Second Brain</button>
  </section>
}

/** Ordinary LU supplies revocation hints only. The protected entry imports the
 * workspace directly and never hydrates these ordinary stores. */
export function SecondBrainPanel(props: { quote?: SelectedBrainQuote; client?: SecondBrainClient }) {
  if (MANUAL_FIRST_C && !PHASE8B_MANUAL_FIRST) return <ProductionWorkspaceLauncher quote={props.quote} />
  return <SecondBrainWorkspace {...props} lifecycle={ordinaryLifecycle} />
}
