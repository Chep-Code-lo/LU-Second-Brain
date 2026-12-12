import { afterEach, beforeEach, expect, it, vi } from 'vitest'
const host = vi.hoisted(() => ({ native: true, invoke: vi.fn() }))
vi.mock('../in-tauri', () => ({ isTauri: () => host.native }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...args: unknown[]) => host.invoke(...args) }))
const commands = ['backup_stores', 'restore_stores', 'chat_backup_conversations', 'chat_backup_clear', 'chat_backup_reveal', 'backup_rag_chunks', 'restore_rag_chunks'] as const
beforeEach(() => { vi.resetModules(); host.native = true; host.invoke.mockReset().mockResolvedValue('native-result') })
afterEach(() => { vi.unstubAllGlobals() })
async function backend(product = true, pilot = false) {
  vi.stubGlobal('__LU_MANUAL_FIRST_C__', product)
  vi.stubGlobal('__LU_PHASE8B_MANUAL_FIRST__', pilot)
  return (await import('../backend')).backendCall
}
it.each(commands)('routes production %s through actual backendCall/invoke', async command => {
  const call = await backend()
  const args = { data: 'synthetic validated-by-native payload', scope: 'synthetic-room' }
  await expect(call(command, args)).resolves.toBe('native-result')
  expect(host.invoke).toHaveBeenCalledExactlyOnceWith(command, args)
})
it.each(['default', 'pilot', 'browser'] as const)('retains all bulk denials for the %s profile', async kind => {
  host.native = kind !== 'browser'
  const call = await backend(kind !== 'default', kind === 'pilot')
  const fetcher = vi.fn(); vi.stubGlobal('fetch', fetcher)
  for (const command of commands) await expect(call(command, {})).rejects.toThrow('owner-specific authorization')
  expect(host.invoke).not.toHaveBeenCalled()
  expect(fetcher).not.toHaveBeenCalled()
})
it('preserves a real native ordinary-backup denial without falling back to a browser or legacy route', async () => {
  const call = await backend()
  host.invoke.mockRejectedValue(new Error('Native main caller or ordinary schema denied'))
  const fetcher = vi.fn(); vi.stubGlobal('fetch', fetcher)
  await expect(call('backup_stores', { data: '{}' })).rejects.toThrow('Native main caller or ordinary schema denied')
  expect(host.invoke).toHaveBeenCalledExactlyOnceWith('backup_stores', { data: '{}' })
  expect(fetcher).not.toHaveBeenCalled()
})
it('keeps unrelated native commands available in the default profile', async () => {
  const call = await backend(false)
  await expect(call('synthetic_unrelated', { value: 1 })).resolves.toBe('native-result')
  expect(host.invoke).toHaveBeenCalledExactlyOnceWith('synthetic_unrelated', { value: 1 })
})
