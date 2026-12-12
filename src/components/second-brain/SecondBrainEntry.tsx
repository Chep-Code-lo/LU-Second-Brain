import { useState } from 'react'
import { Modal } from '../ui/Modal'
import { SecondBrainPanel, type SelectedBrainQuote } from './SecondBrainPanel'

/** Opening the workspace itself does not read records or request a grant. */
export function SecondBrainEntry({ quote, label = 'Second Brain' }: { quote?: SelectedBrainQuote; label?: string }) {
  const [open, setOpen] = useState(false)
  return <>
    <button className="rounded border border-gray-300 px-2 py-1 text-xs dark:border-white/20" onClick={() => setOpen(true)}>{label}</button>
    <Modal open={open} onClose={() => setOpen(false)} title="Second Brain - Manual-first" maxWidth="max-w-3xl">
      {open && <SecondBrainPanel quote={quote} />}
    </Modal>
  </>
}
