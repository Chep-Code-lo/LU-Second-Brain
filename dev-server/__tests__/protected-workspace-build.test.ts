import { copyFile, mkdtemp, mkdir, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { build } from 'vite'
import { expect, it } from 'vitest'
import { protectedWorkspaceBuild } from '../../src/dev/protected-workspace-build'

async function fixture(unreviewed: boolean) {
  const root = await mkdtemp(join(tmpdir(), 'lu-protected-graph-'))
  await mkdir(join(root, 'src', 'protected'), { recursive: true })
  await mkdir(join(root, 'src', 'api', 'cloud'), { recursive: true })
  await writeFile(join(root, 'second-brain.html'), '<div id="root"></div><script type="module" src="/src/protected/second-brain.tsx"></script>')
  await writeFile(join(root, 'src', 'protected', 'second-brain.tsx'), unreviewed
    ? 'window.addEventListener("click", async () => { const module = await import("../api/cloud/fixture"); module.run() })'
    : 'document.getElementById("root").textContent = "Synthetic protected workspace"')
  await writeFile(join(root, 'src', 'api', 'cloud', 'fixture.ts'), 'export function run() { return fetch("https://example.invalid/protected") }')
  return { root, run: () => build({ root, configFile: false, logLevel: 'silent',
    plugins: [protectedWorkspaceBuild(true)],
    build: { write: false, rolldownOptions: { input: resolve(root, 'second-brain.html') } },
  }) }
}

it('builds an isolated protected entry and emits only its actual resources', async () => {
  const sample = await fixture(false)
  try {
    const built = await sample.run()
    const outputs = (Array.isArray(built) ? built.flatMap(result => result.output) : 'output' in built ? built.output : [])
    const manifest = outputs.find(output => output.type === 'asset' && output.fileName === 'protected-workspace-manifest.json')
    expect(manifest?.type).toBe('asset')
    if (!manifest || manifest.type !== 'asset') throw new Error('Protected manifest missing')
    const parsed = JSON.parse(String(manifest.source)) as { resources: string[]; modules: string[] }
    expect(parsed.resources).toContain('/second-brain.html')
    expect(parsed.modules).toContain('src/protected/second-brain.tsx')
    expect(parsed.modules.some(module => module.includes('cloud/'))).toBe(false)
  } finally { await rm(sample.root, { recursive: true, force: true }) }
})

it('rejects an unreviewed cloud dependency behind a lazy import in the real emitted graph', async () => {
  const sample = await fixture(true)
  try { await expect(sample.run()).rejects.toThrow(/Unreviewed module reached protected bootstrap.*cloud/) }
  finally { await rm(sample.root, { recursive: true, force: true }) }
})

it('gives the real protected page an explicit emitted icon inside its exact resource manifest', async () => {
  // Without an explicit icon WebView2 asks for /favicon.ico. That unlisted
  // request must remain denied; the packaged page must name its own asset.
  const html = await readFile(new URL('../../second-brain.html', import.meta.url), 'utf8')
  const icon = html.match(/<link\b[^>]*rel="icon"[^>]*href="([^"]+)"[^>]*>/)
  expect(icon, 'Protected entry must prevent the implicit /favicon.ico request').not.toBeNull()
  if (!icon) throw new Error('Protected icon declaration missing')
  expect(icon[1]).toBe('/src-tauri/icons/32x32.png?no-inline')
  const sample = await fixture(false)
  try {
    await mkdir(join(sample.root, 'src-tauri', 'icons'), { recursive: true })
    const sourceIcon = new URL('../../src-tauri/icons/32x32.png', import.meta.url)
    await copyFile(sourceIcon, join(sample.root, 'src-tauri', 'icons', '32x32.png'))
    await writeFile(join(sample.root, 'second-brain.html'), html)
    const built = await sample.run()
    const outputs = Array.isArray(built) ? built.flatMap(result => result.output) : 'output' in built ? built.output : []
    const emittedHtml = outputs.find(output => output.type === 'asset' && output.fileName === 'second-brain.html')
    const manifest = outputs.find(output => output.type === 'asset' && output.fileName === 'protected-workspace-manifest.json')
    if (!emittedHtml || emittedHtml.type !== 'asset' || !manifest || manifest.type !== 'asset') throw new Error('Protected output missing')
    const emittedIcon = String(emittedHtml.source).match(/<link\b[^>]*rel="icon"[^>]*href="([^"]+)"[^>]*>/)?.[1]
    expect(emittedIcon).toMatch(/^\/assets\/[^/?#]+\.png$/)
    const resources = (JSON.parse(String(manifest.source)) as { resources: string[] }).resources
    expect(resources).toContain(emittedIcon)
    expect(resources).not.toContain('/favicon.ico')
    const asset = outputs.find(output => '/' + output.fileName === emittedIcon)
    if (!asset || asset.type !== 'asset') throw new Error('Emitted icon missing')
    expect(Buffer.from(asset.source)).toEqual(await readFile(sourceIcon))
  } finally { await rm(sample.root, { recursive: true, force: true }) }
})
