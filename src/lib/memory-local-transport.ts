/** Native process status is authoritative for the current local port. */
export async function postManagedMemory(
  url: string,
  path: '/v1/chat/completions' | '/v1/embeddings',
  init: RequestInit,
  current: () => boolean,
  status: () => Promise<{ running: boolean; port: number }>,
  transport: typeof fetch = fetch,
): Promise<Response> {
  const denied = () => new Error('Memory destination is unavailable or authority expired.')
  if (!current() || init.signal?.aborted) throw denied()
  const process = await status()
  if (!current() || init.signal?.aborted || !process?.running || !Number.isInteger(process.port) ||
    process.port < 1 || process.port > 65535 || url !== 'http://127.0.0.1:' + process.port + path) throw denied()
  return transport(url, { ...init, method: 'POST', headers: { 'content-type': 'application/json' },
    credentials: 'omit', redirect: 'error' })
}
