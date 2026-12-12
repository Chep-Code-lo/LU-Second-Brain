// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'

const state = vi.hoisted(() => {
  vi.stubGlobal('__LU_MANUAL_FIRST_C__', true)
  vi.stubGlobal('__LU_PHASE8B_MANUAL_FIRST__', false)
  return { key: 'a', blocked: false, listeners: new Set<() => void>(), invoke: vi.fn() }
})
vi.mock('@tauri-apps/api/core', () => ({ invoke: state.invoke }))
vi.mock('../SecondBrainWorkspace', () => ({ SecondBrainWorkspace: () => null }))
vi.mock('../../../lib/second-brain-lifecycle', () => ({
  secondBrainContext: (source?: () => boolean) => ({ key: state.key, blocked: state.blocked || (source ? !source() : false) }),
  watchSecondBrainContext: (fn: () => void) => { state.listeners.add(fn); return () => { state.listeners.delete(fn) } },
}))
import { SecondBrainPanel } from '../SecondBrainPanel'

beforeEach(() => { state.key = 'a'; state.blocked = false; state.invoke.mockReset().mockResolvedValue(null) })
afterEach(cleanup)
const quote = (current = () => true) => ({ title: 'User selected text', content: 'Untrusted ordinary quotation',
  source: { conversationId: 'room', messageId: 'message', revision: 1, digest: 'a'.repeat(64) }, current })

it('hands off only a pending untrusted draft without unlock or data access', async () => {
  const draft = quote()
  render(<SecondBrainPanel quote={draft} />)
  expect(state.invoke).not.toHaveBeenCalled()
  fireEvent.click(screen.getByRole('button', { name: 'Open Second Brain' }))
  await waitFor(() => expect(state.invoke).toHaveBeenCalledWith('open_second_brain_workspace', {
    draft: { title: draft.title, content: draft.content, source: draft.source },
  }))
  expect(state.invoke.mock.calls.map(call => call[0])).toEqual(['open_second_brain_workspace'])
})

it.each(['unmount', 'context round trip', 'quote change'] as const)('denies a stale launch after %s during IPC import', async reason => {
  let valid = true
  const view = render(<SecondBrainPanel quote={quote(() => valid)} />)
  fireEvent.click(screen.getByRole('button', { name: 'Open Second Brain' }))
  if (reason === 'unmount') view.unmount()
  if (reason === 'context round trip') {
    state.key = 'b'; state.listeners.forEach(fn => fn())
    state.key = 'a'; state.listeners.forEach(fn => fn())
  }
  if (reason === 'quote change') valid = false
  await new Promise(resolve => setTimeout(resolve, 0))
  expect(state.invoke.mock.calls.some(call => call[0] === 'open_second_brain_workspace')).toBe(false)
})
