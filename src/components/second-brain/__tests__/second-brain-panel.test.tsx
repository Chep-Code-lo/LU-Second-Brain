// @vitest-environment jsdom
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { createSecondBrainClient, type NativeMemory } from '../../../lib/second-brain-client'

const context = vi.hoisted(() => ({ key: 'context-a', blocked: false, reason: '', listeners: new Set<() => void>() }))
vi.mock('../../../lib/second-brain-lifecycle', () => ({
  secondBrainContext: () => ({ key: context.key, blocked: context.blocked, reason: context.reason }),
  watchSecondBrainContext: (fn: () => void) => { context.listeners.add(fn); return () => { context.listeners.delete(fn) } },
}))
import { SecondBrainPanel } from '../SecondBrainPanel'
import { SecondBrainWorkspace } from '../SecondBrainWorkspace'

const scope = { project: 'native-project', label: 'Local Second Brain' }
const blank: NativeMemory = { id: 'native-record', title: 'Synthetic title', content: 'Synthetic content', kind: 'user-fact', revision: 1,
  status: 'pending', sensitive: false, created: 1, updated: 1 }
const snapshotId = 'a'.repeat(32), staleSnapshotId = 'b'.repeat(32)
function fixture() {
  let record: NativeMemory | null = null, invalidate: (() => void) | undefined, search: (() => Promise<unknown>) | undefined
  let snapshotAction: (() => Promise<unknown>) | undefined
  let primaryUnreadable = false
  const invoke = vi.fn(async (command: string, args: { request: Record<string, unknown> }) => {
    const r = args.request
    if (command.endsWith('_status')) return { available: true, locked: true, reason: '', identityMode: 'local-device-only', profile: 'manual-first-c', scope: null, generation: null,
      capabilities: { manualCrud: true, review: true, lexicalSearch: true, semanticSearch: false, documents: false, graph: false } }
    if (command.endsWith('_unlock')) return { lease: { token: 'native-issued-opaque', generation: 1 }, scope, expiresInMs: 900_000 }
    if (command.endsWith('_lock')) return null
    if (command.endsWith('_list')) {
      if (primaryUnreadable) throw new Error('Synthetic corrupt primary partition')
      return record ? [{ ...record }] : []
    }
    if (command.endsWith('_search')) return search ? search() : record ? [{ ...record }] : []
    if (command.endsWith('_snapshots')) return [
      { id: snapshotId, head: '11111111-1111-4111-8111-111111111111', fresh: true },
      { id: staleSnapshotId, head: '22222222-2222-4222-8222-222222222222', fresh: false },
    ]
    if (command.endsWith('_snapshot_create') || command.endsWith('_snapshot_restore')) {
      if (snapshotAction) return snapshotAction()
      invalidate?.()
      return { id: command.endsWith('_snapshot_restore') ? r.id : snapshotId, locked: true }
    }
    if (command.endsWith('_create')) { record = { ...blank, title: String(r.title), content: String(r.content) }; return { ...record } }
    if (command.endsWith('_get')) return { ...record }
    if (command.endsWith('_source')) return { id: record!.id, revision: record!.revision,
      evidence: [{ actor: 'explicit-user', evidence: '<script>untrusted citation</script>', revision: 1, at: 1 }],
      chatSource: { conversationId: 'synthetic-chat', messageId: 'synthetic-msg', revision: 1, digest: 'a'.repeat(64), trust: 'user-supplied' } }
    if (command.endsWith('_review')) { record = { ...record!, status: 'verified', revision: record!.revision + 1 }; return { ...record } }
    if (command.endsWith('_update')) { record = { ...record!, title: String(r.title), content: String(r.content), status: 'pending', revision: record!.revision + 1 }; return { ...record } }
    if (command.endsWith('_delete')) { record = null; return null }
    throw new Error('Unexpected native command')
  })
  const client = createSecondBrainClient({ invoke, async listenInvalidated(handler) { invalidate = handler; return () => { invalidate = undefined } } }, () => context.key)
  return { client, invoke, invalidate: () => invalidate?.(), deferSearch(fn: () => Promise<unknown>) { search = fn },
    deferSnapshot(fn: () => Promise<unknown>) { snapshotAction = fn }, corruptPrimary() { primaryUnreadable = true } }
}
async function unlock() {
  fireEvent.click(screen.getByRole('button', { name: 'Check native availability' }))
  await waitFor(() => expect((screen.getByRole('button', { name: 'Unlock with native approval' }) as HTMLButtonElement).disabled).toBe(false))
  fireEvent.click(screen.getByRole('button', { name: 'Unlock with native approval' }))
  await waitFor(() => expect(screen.getByText(/Current native scope loaded/)).toBeTruthy())
}
async function save() {
  fireEvent.change(screen.getByRole('textbox', { name: 'Native memory title' }), { target: { value: 'Synthetic title' } })
  fireEvent.change(screen.getByRole('textbox', { name: 'Native memory content' }), { target: { value: 'Synthetic content' } })
  fireEvent.click(screen.getByRole('button', { name: 'Save to Second Brain' }))
  await waitFor(() => expect(screen.getByText(/Saved as pending/)).toBeTruthy())
}
beforeEach(() => { context.key = 'context-a'; context.blocked = false; context.reason = ''; context.listeners.clear() })
afterEach(() => { cleanup(); vi.restoreAllMocks() })

test('render is inert; a native grant is requested only after explicit availability and unlock gestures', async () => {
  const f = fixture(); const fetcher = vi.spyOn(globalThis, 'fetch')
  render(<SecondBrainPanel client={f.client} />)
  expect(f.invoke).not.toHaveBeenCalled(); expect(fetcher).not.toHaveBeenCalled()
  expect((screen.getByRole('button', { name: 'Save to Second Brain' }).closest('fieldset') as HTMLFieldSetElement).disabled).toBe(true)
  await unlock()
  expect(f.invoke.mock.calls.map(([name]) => name)).toEqual([
    'second_brain_status', 'second_brain_unlock', 'second_brain_list'])
  expect(screen.getByText(/Local Second Brain \(native-project\)/)).toBeTruthy()
  expect(fetcher).not.toHaveBeenCalled()
})

test('explicit save review edit and forget use native CAS and never confirm an unsaved edit', async () => {
  const f = fixture(); render(<SecondBrainPanel client={f.client} />); await unlock(); await save()
  fireEvent.click(screen.getByRole('button', { name: 'Confirm reviewed memory' }))
  await waitFor(() => expect(screen.getByText('Confirmed by explicit manual review.')).toBeTruthy())
  fireEvent.change(screen.getByRole('textbox', { name: 'Native memory content' }), { target: { value: 'Edited synthetic content' } })
  expect((screen.getByRole('button', { name: 'Confirm reviewed memory' }) as HTMLButtonElement).disabled).toBe(true)
  fireEvent.click(screen.getByRole('button', { name: 'Save edit as pending' }))
  await waitFor(() => expect(screen.getByText(/Saved as pending/)).toBeTruthy())
  fireEvent.click(screen.getByRole('button', { name: 'Confirm reviewed memory' }))
  await waitFor(() => expect(f.invoke.mock.calls.filter(([name]) => name.endsWith('_review'))).toHaveLength(2))
  expect(f.invoke.mock.calls.filter(([name]) => name.endsWith('_review')).map(([, args]) => args.request.revision)).toEqual([1, 3])
  await waitFor(() => expect(screen.getByText('Confirmed by explicit manual review.')).toBeTruthy())
  fireEvent.click(screen.getByRole('button', { name: 'Forget memory' }))
  expect(f.invoke.mock.calls.filter(([name]) => name.endsWith('_delete'))).toHaveLength(0)
  fireEvent.click(screen.getByRole('button', { name: 'Confirm forget memory' }))
  await waitFor(() => expect(screen.getByText(/Forgotten in the native repository/)).toBeTruthy())
  expect(f.invoke.mock.calls.find(([name]) => name.endsWith('_delete'))?.[1].request).toMatchObject({ id: 'native-record', revision: 4 })
})

test('source display escapes untrusted evidence and labels chat provenance as user-supplied', async () => {
  const f = fixture(); const view = render(<SecondBrainPanel client={f.client} />); await unlock(); await save()
  fireEvent.click(screen.getByRole('button', { name: 'View source and provenance' }))
  const proof = await screen.findByRole('region', { name: 'Native memory provenance' })
  expect(proof.textContent).toContain('User-supplied chat citation')
  expect(proof.textContent).toContain('does not authenticate legacy chat history')
  expect(proof.textContent).toContain('<script>untrusted citation</script>')
  expect(view.container.querySelector('script')).toBeNull()
})

test('native invalidation clears protected editor rows and rejects late search results', async () => {
  const f = fixture(); render(<SecondBrainPanel client={f.client} />); await unlock(); await save()
  let complete!: (value: unknown) => void
  f.deferSearch(() => new Promise(resolve => { complete = resolve }))
  fireEvent.change(screen.getByRole('textbox', { name: 'Search native knowledge' }), { target: { value: 'synthetic' } })
  fireEvent.click(screen.getByRole('button', { name: 'Search my knowledge' }))
  await waitFor(() => expect(complete).toBeTypeOf('function'))
  f.invalidate(); complete([{ ...blank, title: 'Stale protected result' }])
  await waitFor(() => expect(screen.getByRole('textbox', { name: 'Native memory content' })).toHaveProperty('value', ''))
  expect(screen.queryByText('Stale protected result - pending')).toBeNull()
  expect(screen.queryByRole('button', { name: 'Synthetic title - pending' })).toBeNull()
})

test('account project privacy mode model provider and conversation transition hints lock the native session', async () => {
  const f = fixture(); render(<SecondBrainPanel client={f.client} />); await unlock(); await save()
  context.key = 'changed-account-project-model-provider-conversation'; context.listeners.forEach(fn => fn())
  await waitFor(() => expect(screen.getByText(/App context changed/)).toBeTruthy())
  expect(f.invoke.mock.calls.some(([name]) => name.endsWith('_lock'))).toBe(true)
  expect(screen.getByRole('textbox', { name: 'Native memory content' })).toHaveProperty('value', '')
  expect(f.client.session().unlocked).toBe(false)
})

test('private or unsupported chat contexts expose no actionable native repository path', () => {
  context.blocked = true; context.reason = 'Private Memory is active.'
  const f = fixture(); render(<SecondBrainPanel client={f.client} />)
  fireEvent.click(screen.getByRole('button', { name: 'Check native availability' }))
  expect(f.invoke).not.toHaveBeenCalled()
  expect(screen.getByRole('alert').textContent).toContain('Private Memory')
  expect(screen.getByText(/Document Library and Knowledge Graph/)).toBeTruthy()
  expect(screen.getByText(/Unavailable for this local-profile adapter/)).toBeTruthy()
})

test('a selected displayed quote is staged only after approval and saved with an explicit user-supplied citation', async () => {
  const f = fixture()
  const source = { conversationId: 'synthetic-chat', messageId: 'synthetic-msg', revision: 1, digest: 'b'.repeat(64) }
  render(<SecondBrainPanel client={f.client} quote={{ title: 'Selected quote', content: 'Only this displayed quote', source, current: () => true }} />)
  expect(screen.getByRole('textbox', { name: 'Native memory content' })).toHaveProperty('value', '')
  expect(f.invoke).not.toHaveBeenCalled()
  await unlock()
  expect(screen.getByRole('textbox', { name: 'Native memory content' })).toHaveProperty('value', 'Only this displayed quote')
  fireEvent.click(screen.getByRole('button', { name: 'Save to Second Brain' }))
  await waitFor(() => expect(screen.getByText(/Saved as pending/)).toBeTruthy())
  expect(f.invoke.mock.calls.find(([name]) => name.endsWith('_create'))?.[1].request).toMatchObject({ title: 'Selected quote', content: 'Only this displayed quote', source })
})

test('a native handoff remains untrusted and cannot save before a separate unlock and user save gesture', async () => {
  const f = fixture()
  const source = { conversationId: 'ordinary-chat', messageId: 'ordinary-message', revision: 3, digest: 'c'.repeat(64) }
  const receiveDraft = vi.fn(async () => ({ title: 'Displayed quote', content: '<script>quoted text</script>', source, current: () => true }))
  render(<SecondBrainWorkspace client={f.client} receiveDraft={receiveDraft} lifecycle={{
    current: () => ({ key: context.key, blocked: context.blocked, reason: context.reason }),
    watch: changed => { context.listeners.add(changed); return () => { context.listeners.delete(changed) } },
  }} />)
  expect(receiveDraft).not.toHaveBeenCalled()
  fireEvent.click(screen.getByRole('button', { name: 'Check native availability' }))
  await waitFor(() => expect(receiveDraft).toHaveBeenCalledTimes(1))
  expect(screen.getByRole('textbox', { name: 'Native memory content' })).toHaveProperty('value', '')
  expect(f.invoke.mock.calls.some(([command]) => command.endsWith('_create') || command.endsWith('_unlock'))).toBe(false)
  fireEvent.click(screen.getByRole('button', { name: 'Unlock with native approval' }))
  await waitFor(() => expect(screen.getByRole('textbox', { name: 'Native memory content' })).toHaveProperty('value', '<script>quoted text</script>'))
  expect(document.querySelector('script')).toBeNull()
  expect(f.invoke.mock.calls.some(([command]) => command.endsWith('_create'))).toBe(false)
  fireEvent.click(screen.getByRole('button', { name: 'Save to Second Brain' }))
  await waitFor(() => expect(f.invoke.mock.calls.find(([command]) => command.endsWith('_create'))?.[1].request).toMatchObject({ source }))
})

test('explicit encrypted snapshot creation clears protected results before native approval and ends locked', async () => {
  const f = fixture(); render(<SecondBrainPanel client={f.client} />)
  expect((screen.getByRole('button', { name: 'Create encrypted snapshot' }) as HTMLButtonElement).disabled).toBe(true)
  await unlock(); await save()
  let finish!: (value: unknown) => void
  f.deferSnapshot(() => new Promise(resolve => { finish = resolve }))
  fireEvent.click(screen.getByRole('button', { name: 'Create encrypted snapshot' }))
  await waitFor(() => expect(finish).toBeTypeOf('function'))
  expect(screen.getByRole('textbox', { name: 'Native memory content' })).toHaveProperty('value', '')
  expect(screen.queryByRole('button', { name: 'Synthetic title - pending' })).toBeNull()
  expect(f.client.session().unlocked).toBe(false)
  f.invalidate(); finish({ id: snapshotId, locked: true })
  await waitFor(() => expect(screen.getByText(/Encrypted snapshot created\. Second Brain is locked/)).toBeTruthy())
  expect(f.invoke.mock.calls.find(([name]) => name.endsWith('_snapshot_create'))?.[1].request).toEqual({ lease: { token: 'native-issued-opaque', generation: 1 } })
  expect((screen.getByRole('button', { name: 'Create encrypted snapshot' }) as HTMLButtonElement).disabled).toBe(true)
  expect(screen.getByText(/Portable key recovery is unavailable/)).toBeTruthy()
  expect(screen.getByText(/full-machine rollback/)).toBeTruthy()
})

test('native receipt refresh and two explicit restore gestures precede separate native approval', async () => {
  const f = fixture(); render(<SecondBrainPanel client={f.client} />); await unlock()
  expect(f.invoke.mock.calls.some(([name]) => name.endsWith('_snapshots'))).toBe(false)
  fireEvent.click(screen.getByRole('button', { name: 'Refresh encrypted snapshots' }))
  await waitFor(() => expect(screen.getByText(/Native encrypted snapshot receipts loaded/)).toBeTruthy())
  expect((screen.getByRole('option', { name: new RegExp(staleSnapshotId) }) as HTMLOptionElement).disabled).toBe(true)
  fireEvent.change(screen.getByRole('combobox', { name: 'Encrypted snapshot' }), { target: { value: staleSnapshotId } })
  expect((screen.getByRole('button', { name: 'Restore selected snapshot' }) as HTMLButtonElement).disabled).toBe(true)
  fireEvent.change(screen.getByRole('combobox', { name: 'Encrypted snapshot' }), { target: { value: snapshotId } })
  fireEvent.click(screen.getByRole('button', { name: 'Restore selected snapshot' }))
  expect(f.invoke.mock.calls.some(([name]) => name.endsWith('_snapshot_restore'))).toBe(false)
  expect(screen.getByText(/this confirmation grants no restore rights/)).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Confirm restore with native approval' }))
  await waitFor(() => expect(screen.getByText(/Encrypted snapshot restored\. Second Brain is locked/)).toBeTruthy())
  expect(f.invoke.mock.calls.find(([name]) => name.endsWith('_snapshot_restore'))?.[1].request).toEqual({ lease: { token: 'native-issued-opaque', generation: 1 }, id: snapshotId })
  expect(screen.getByRole('combobox', { name: 'Encrypted snapshot' }).children).toHaveLength(1)
  expect(f.client.session().unlocked).toBe(false)
})

test('snapshot decline clears protected data and reports an unconfirmed outcome without native private details', async () => {
  const f = fixture(); render(<SecondBrainPanel client={f.client} />); await unlock(); await save()
  f.deferSnapshot(async () => { throw new Error('C:\\private-profile\\raw-key-details') })
  fireEvent.click(screen.getByRole('button', { name: 'Create encrypted snapshot' }))
  await waitFor(() => expect(screen.getByText(/Snapshot completion was not confirmed/)).toBeTruthy())
  expect(screen.getByRole('textbox', { name: 'Native memory content' })).toHaveProperty('value', '')
  expect(screen.queryByText(/raw-key-details/)).toBeNull()
  expect(f.client.session().unlocked).toBe(false)
})

test('context A-B-A during snapshot approval suppresses the delayed completion and clears receipt selection', async () => {
  const f = fixture(); render(<SecondBrainPanel client={f.client} />); await unlock()
  let finish!: (value: unknown) => void
  f.deferSnapshot(() => new Promise(resolve => { finish = resolve }))
  fireEvent.click(screen.getByRole('button', { name: 'Create encrypted snapshot' }))
  await waitFor(() => expect(finish).toBeTypeOf('function'))
  context.key = 'context-b'; context.listeners.forEach(fn => fn())
  context.key = 'context-a'; context.listeners.forEach(fn => fn())
  finish({ id: snapshotId, locked: true })
  await waitFor(() => expect(screen.getByText(/App context changed/)).toBeTruthy())
  expect(screen.queryByText(/Encrypted snapshot created\./)).toBeNull()
  expect(screen.queryByText(/Encrypted snapshot restored\./)).toBeNull()
  expect(screen.getByRole('combobox', { name: 'Encrypted snapshot' }).children).toHaveLength(1)
})

test('cancelling a pending snapshot requests native revocation and cannot display its later completion', async () => {
  const f = fixture(); render(<SecondBrainPanel client={f.client} />); await unlock()
  let finish!: (value: unknown) => void
  f.deferSnapshot(() => new Promise(resolve => { finish = resolve }))
  fireEvent.click(screen.getByRole('button', { name: 'Create encrypted snapshot' }))
  await waitFor(() => expect(finish).toBeTypeOf('function'))
  fireEvent.click(screen.getByRole('button', { name: 'Cancel snapshot action and lock' }))
  expect(f.invoke.mock.calls.some(([name]) => name.endsWith('_lock'))).toBe(true)
  finish({ id: snapshotId, locked: true })
  await waitFor(() => expect(screen.getByText(/Snapshot cancellation requested/)).toBeTruthy())
  expect(screen.queryByText(/Encrypted snapshot created\./)).toBeNull()
  expect(f.client.session().unlocked).toBe(false)
})

test('snapshot recovery unlock reaches the independent witness catalog without reading a corrupt primary partition', async () => {
  const f = fixture(); f.corruptPrimary(); render(<SecondBrainPanel client={f.client} />)
  fireEvent.click(screen.getByRole('button', { name: 'Check native availability' }))
  await waitFor(() => expect((screen.getByRole('button', { name: 'Unlock for snapshot recovery' }) as HTMLButtonElement).disabled).toBe(false))
  fireEvent.click(screen.getByRole('button', { name: 'Unlock for snapshot recovery' }))
  await waitFor(() => expect(screen.getByText(/Snapshot recovery unlocked without reading the primary partition/)).toBeTruthy())
  expect(f.invoke.mock.calls.map(([name]) => name)).toEqual(['second_brain_status', 'second_brain_unlock'])
  expect(f.client.session().unlocked).toBe(true)
  fireEvent.click(screen.getByRole('button', { name: 'Refresh encrypted snapshots' }))
  await waitFor(() => expect(screen.getByText(/Native encrypted snapshot receipts loaded/)).toBeTruthy())
  expect(f.invoke.mock.calls.map(([name]) => name)).toEqual(['second_brain_status', 'second_brain_unlock', 'second_brain_snapshots'])
  expect(screen.getByRole('textbox', { name: 'Native memory content' })).toHaveProperty('value', '')
})
