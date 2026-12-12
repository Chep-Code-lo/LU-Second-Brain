import type { Plugin } from 'vite'

const applicationModules = new Set([
  'src/api/in-tauri.ts', 'src/api/second-brain.ts',
  'src/components/second-brain/SecondBrainLibrary.tsx',
  'src/components/second-brain/SecondBrainWorkspace.tsx',
  'src/index.css', 'src/lib/second-brain-client.ts',
  'src/protected/second-brain.tsx', 'src/types/json-guards.ts',
])
const packagedModules = /^(?:react(?:-dom)?|scheduler)\//
const nativeModules = new Set([
  '@tauri-apps/api/core.js', '@tauri-apps/api/event.js',
  '@tauri-apps/api/external/tslib/tslib.es6.js',
])
const buildModules = new Set(['\0rolldown/runtime.js', '\0vite/modulepreload-polyfill.js', '\0vite/preload-helper.js'])

/** Inspect the emitted graph, including dynamic imports. Protected bootstrap
 * must never depend on the ordinary store/provider/backup/service lifecycle. */
export function protectedWorkspaceBuild(enabled: boolean): Plugin {
  return {
    name: 'lu-protected-workspace-boundary',
    apply: 'build',
    enforce: 'post',
    generateBundle: {
      order: 'post',
      handler(_options, bundle) {
        if (!enabled) return
        const entry = Object.values(bundle).find(item => item.type === 'chunk'
          && item.isEntry && item.facadeModuleId?.replaceAll('\\', '/').endsWith('/second-brain.html'))
        if (!entry || entry.type !== 'chunk') this.error('Protected workspace entry is missing')
        const visited = new Set<string>()
        const resources = new Set<string>(['/second-brain.html'])
        const modules = new Set<string>()
        const visit = (name: string) => {
          if (visited.has(name)) return
          visited.add(name)
          const item = bundle[name]
          if (!item) this.error(`Protected workspace dependency is missing: ${name}`)
          resources.add('/' + name)
          if (item.type !== 'chunk') return
          for (const id of Object.keys(item.modules)) {
            const normalized = id.replaceAll('\\', '/')
            const at = normalized.lastIndexOf('/src/')
            const packageAt = normalized.lastIndexOf('/node_modules/')
            const application = at >= 0 ? normalized.slice(at + 1) : undefined
            const packaged = packageAt >= 0 ? normalized.slice(packageAt + '/node_modules/'.length) : undefined
            const html = normalized === entry.facadeModuleId?.replaceAll('\\', '/')
            if (!(application !== undefined && applicationModules.has(application))
              && !(packaged !== undefined && (packagedModules.test(packaged) || nativeModules.has(packaged)))
              && !html && !buildModules.has(normalized)) {
              this.error(`Unreviewed module reached protected bootstrap: ${normalized}`)
            }
            modules.add(application ?? (packaged !== undefined ? 'node_modules/' + packaged : html ? 'second-brain.html' : normalized))
          }
          for (const dependency of [...item.imports, ...item.dynamicImports]) visit(dependency)
          const metadata = (item as typeof item & { viteMetadata?: { importedCss?: Set<string>; importedAssets?: Set<string> } }).viteMetadata
          for (const asset of [...(metadata?.importedCss ?? []), ...(metadata?.importedAssets ?? [])]) visit(asset)
        }
        visit(entry.fileName)
        this.emitFile({ type: 'asset', fileName: 'protected-workspace-manifest.json', source: JSON.stringify({
          version: 1, entry: 'second-brain.html', resources: [...resources].sort(), modules: [...modules].sort(),
        }, null, 2) + '\n' })
      },
    },
  }
}
