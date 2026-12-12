// @vitest-environment jsdom
import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { createSecondBrainClient, type BrainTransport } from '../../../lib/second-brain-client'
import { SecondBrainWorkspace } from '../SecondBrainWorkspace'

const scope = { project: 'snapshot-test-project', label: 'Local Second Brain' }
const receiptId = 'a'.repeat(32)
const lease = { token: 'snapshot-test-opaque', generation: 1 }
const capabilities = { manualCrud: true, review: true, lexicalSearch: true, semanticSearch: false, documents: false, graph: false }
const clients: ReturnType<typeof createSecondBrainClient>[] = []

/** IPC fixture only: the actual workspace and client run unchanged. The
 * transport models native grant consumption and a separately gated approval;
 * it does not constitute native or actual-candidate authorization evidence. */
function fixture() {
  let nativeGrant: typeof lease | null = null
  let finishStatus: ((value: unknown) => void) | undefined
  let rejectStatus: ((error: Error) => void) | undefined
  let deferStatus = false
  let beginSnapshot!: () => void
  const queuedSnapshot = new Promise<void>(resolve => { beginSnapshot = resolve })
  let decideSnapshot!: (approved: boolean) => void
  const separateApproval = new Promise<boolean>(resolve => { decideSnapshot = resolve })
  const native = { prompts: 0, executions: 0 }
  const status = () => ({ available: true, locked: !nativeGrant, reason: '', identityMode: 'local-device-only', profile: 'manual-first-c',
    scope: nativeGrant ? scope : null, generation: nativeGrant?.generation ?? null, capabilities })
  const invoke = vi.fn<BrainTransport['invoke']>(async (command, { request }) => {
    if (command === 'second_brain_status') {
      if (deferStatus) return new Promise((resolve, reject) => { finishStatus = resolve; rejectStatus = reject })
      return status()
    }
    if (command === 'second_brain_unlock') {
      nativeGrant = { ...lease }
      return { lease: nativeGrant, scope, expiresInMs: 900_000 }
    }
    if (command === 'second_brain_lock') { nativeGrant = null; return null }
    if (command === 'second_brain_snapshot_create') {
      // Exercise the real dispatch-to-begin-operation interval. A renderer
      // lock issued in that interval must remove this modeled Read grant.
      await queuedSnapshot
      const grant = request.lease as typeof lease | undefined
      if (!nativeGrant || grant?.token !== nativeGrant.token || grant.generation !== nativeGrant.generation) throw new Error('no native approval')
      native.prompts++
      const approved = await separateApproval
      if (!approved || !nativeGrant) { nativeGrant = null; throw new Error('native snapshot approval declined') }
      native.executions++
      nativeGrant = null
      return { id: receiptId, locked: true }
    }
    if (command === 'second_brain_list') {
      const grant = request.lease as typeof lease | undefined
      if (!nativeGrant || grant?.token !== nativeGrant.token || grant.generation !== nativeGrant.generation) throw new Error('no native approval')
      return []
    }
    throw new Error('Unexpected fixture IPC')
  })
  const client = createSecondBrainClient({ invoke }, () => 'protected-window-lifetime')
  clients.push(client)
  return { client, invoke, native, beginSnapshot, decideSnapshot,
    delayStatus() { deferStatus = true },
    finishStatus(value: unknown = status()) { if (!finishStatus) throw new Error('No pending status'); finishStatus(value) },
    failStatus() { if (!rejectStatus) throw new Error('No pending status'); rejectStatus(new Error('Synthetic status transport failure')) },
  }
}

afterEach(() => { cleanup(); clients.splice(0).forEach(client => client.dispose()); vi.restoreAllMocks() })

async function unlock(f: ReturnType<typeof fixture>) {
  render(<SecondBrainWorkspace client={f.client} lifecycle={{ current: () => ({ key: 'protected-window-lifetime', blocked: false, reason: '' }), watch: () => () => {} }} />)
  fireEvent.click(screen.getByRole('button', { name: 'Check native availability' }))
  await waitFor(() => expect((screen.getByRole('button', { name: 'Unlock with native approval' }) as HTMLButtonElement).disabled).toBe(false))
  fireEvent.click(screen.getByRole('button', { name: 'Unlock with native approval' }))
  await waitFor(() => expect(screen.getByText(/Current native scope loaded/)).toBeTruthy())
}

test.each(['resolve', 'reject', 'malformed'] as const)('an earlier focus check (%s) cannot revoke the Read grant before the separate snapshot approval begins', async outcome => {
  const f = fixture(); await unlock(f)
  f.delayStatus()
  fireEvent.focus(window)
  expect(f.invoke.mock.calls.filter(([command]) => command === 'second_brain_status')).toHaveLength(2)
  fireEvent.click(screen.getByRole('button', { name: 'Create encrypted snapshot' }))
  expect(f.client.session().unlocked).toBe(false)
  expect(f.native.prompts).toBe(0)
  expect(f.native.executions).toBe(0)
  await act(async () => {
    if (outcome === 'reject') f.failStatus()
    else if (outcome === 'malformed') f.finishStatus({})
    else f.finishStatus()
  })
  await act(async () => { f.beginSnapshot() })
  await waitFor(() => expect(f.native.prompts).toBe(1))
  expect(f.invoke.mock.calls.filter(([command]) => command === 'second_brain_lock')).toHaveLength(0)
  expect(f.native.executions).toBe(0)
  await act(async () => { f.decideSnapshot(true) })
  await waitFor(() => expect(screen.getByText(/Encrypted snapshot created/)).toBeTruthy())
  expect(f.native.executions).toBe(1)
  expect(f.client.session().unlocked).toBe(false)
})

test.each(['reject', 'malformed'] as const)('a current focus status failure (%s) still revokes its native grant', async outcome => {
  const f = fixture(); await unlock(f)
  f.delayStatus(); fireEvent.focus(window)
  await act(async () => {
    if (outcome === 'reject') f.failStatus()
    else f.finishStatus({})
  })
  expect(f.invoke.mock.calls.filter(([command]) => command === 'second_brain_lock')).toHaveLength(1)
  expect(f.client.session().unlocked).toBe(false)
  expect(screen.getByText('None - locked')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Create encrypted snapshot' }))
  expect(f.invoke.mock.calls.filter(([command]) => command === 'second_brain_snapshot_create')).toHaveLength(0)
  expect(f.native.prompts).toBe(0)
  expect(f.native.executions).toBe(0)
})

test('declining the separate approval performs no snapshot and the next authorized operation can succeed', async () => {
  const f = fixture(); await unlock(f)
  fireEvent.click(screen.getByRole('button', { name: 'Create encrypted snapshot' }))
  await act(async () => { f.beginSnapshot() })
  expect(f.native.prompts).toBe(1)
  expect(f.native.executions).toBe(0)
  await act(async () => { f.decideSnapshot(false) })
  expect(screen.getByText(/Snapshot completion was not confirmed/)).toBeTruthy()
  expect(f.client.session().unlocked).toBe(false)
  fireEvent.click(screen.getByRole('button', { name: 'Unlock with native approval' }))
  await waitFor(() => expect(screen.getByText(/Current native scope loaded/)).toBeTruthy())
  await expect(f.client.list()).resolves.toEqual([])
})

test('explicit snapshot cancellation revokes native access while a separate approval is pending', async () => {
  const f = fixture(); await unlock(f)
  fireEvent.click(screen.getByRole('button', { name: 'Create encrypted snapshot' }))
  await act(async () => { f.beginSnapshot() })
  expect(f.native.prompts).toBe(1)
  expect(f.native.executions).toBe(0)
  fireEvent.click(screen.getByRole('button', { name: 'Cancel snapshot action and lock' }))
  expect(f.invoke.mock.calls.filter(([command]) => command === 'second_brain_lock')).toHaveLength(1)
  await act(async () => { f.decideSnapshot(true) })
  expect(f.native.executions).toBe(0)
  expect(screen.getByText(/Snapshot cancellation requested/)).toBeTruthy()
  expect(screen.queryByText(/Encrypted snapshot created/)).toBeNull()
  expect(f.client.session().unlocked).toBe(false)
})
