import { expect, it, vi } from 'vitest'

const mocks = vi.hoisted(() => ({
  send: vi.fn(),
  memory: vi.fn(async () => ({ synthetic: { dim: 2, contentHash: 'fixture', vector: [0, 1] } })),
}))
vi.mock('../../api/backend', () => ({backendCall: mocks.send}))
vi.mock('../memoryEmbedDB', () => ({exportAll: mocks.memory, memoryVectorsRevision: () => 1}))
vi.mock('../ragDB', () => ({exportAllChunks: async () => ({}), ragChunksRevision: () => 1}))
import { backupRagChunksIfChanged } from '../rag-backup'
import { collectStoreSnapshot } from '../store-backup'

it('holds a mixed document and memory vector snapshot before native dispatch', async () => {
  expect(await backupRagChunksIfChanged()).toBe('failed')
  expect(mocks.memory).not.toHaveBeenCalled()
  expect(mocks.send).not.toHaveBeenCalled()
})
it('omits the protected collection from a portable store snapshot', async () => {
  const key = 'locally-uncensored-memory'
  const getItem = vi.fn((k: string) => k === key ? 'synthetic protected value' : null)
  vi.stubGlobal('localStorage', {getItem})
  try {
    const snapshot = await collectStoreSnapshot()
    expect(snapshot).not.toHaveProperty(key)
    expect(getItem).not.toHaveBeenCalledWith(key)
  } finally { vi.unstubAllGlobals() }
})

it.each(['backup_stores','restore_stores','chat_backup_conversations','chat_backup_clear','chat_backup_reveal'])(
  'holds legacy %s before either transport is selected', async command => {
    const {backendCall} = await vi.importActual<typeof import('../../api/backend')>('../../api/backend')
    const transport = vi.fn()
    vi.stubGlobal('fetch',transport)
    try {
      await expect(backendCall(command,{data:'sample'})).rejects.toThrow('owner-specific authorization')
      expect(transport).not.toHaveBeenCalled()
    } finally { vi.unstubAllGlobals() }
  },
)
