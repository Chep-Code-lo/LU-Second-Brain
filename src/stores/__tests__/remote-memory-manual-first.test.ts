import { afterEach, beforeEach, expect, it, vi } from 'vitest'
vi.mock('../../lib/phase8b-build', () => ({ PHASE8B_MANUAL_FIRST: true }))
vi.mock('../../api/backend', () => ({ backendCall: vi.fn(), isTauri: () => true }))
import { backendCall } from '../../api/backend'
import { useMemoryStore, __setMemoryEmbedFn } from '../memoryStore'
import { useCloudAuthStore } from '../cloudAuthStore'
import { useRemoteStore } from '../remoteStore'

const call = vi.mocked(backendCall)
const select = useMemoryStore.getState().getMemoriesForPrompt
beforeEach(() => {
  call.mockReset().mockResolvedValue({ port: 11435, passcode: 'fixture' })
  useRemoteStore.setState({ enabled: false, loading: false })
  useCloudAuthStore.getState().setSignedOut()
  __setMemoryEmbedFn(async () => [])
  useMemoryStore.setState({ entries: [], activeMemoryOwner: null })
})
afterEach(async () => {
  await useRemoteStore.getState().stopServer()
  useMemoryStore.setState({ getMemoriesForPrompt: select })
  __setMemoryEmbedFn()
})

it.each(['startServer', 'restart'] as const)('Manual First %s excludes even locally written ordinary memory', async method => {
  const content = 'Synthetic ordinary local preference'
  const id = useMemoryStore.getState().addMemory({ type: 'user', title: 'Fixture', description: '', content, tags: [], source: 'manual' })
  expect(useMemoryStore.getState().entries.find(entry => entry.id === id)?.rendererOrigin).toBe('legacy-write')
  const read = vi.fn(() => select('', 8192))
  useMemoryStore.setState({ getMemoriesForPrompt: read })
  await useRemoteStore.getState()[method]('fixture-model', 'ordinary prompt')
  const command = method === 'restart' ? 'restart_remote_server' : 'start_remote_server'
  expect(call.mock.calls.find(([name]) => name === command)?.[1]?.systemPrompt).toBe('ordinary prompt')
  expect(read).not.toHaveBeenCalled()
  expect(JSON.stringify(call.mock.calls)).not.toContain(content)
})
