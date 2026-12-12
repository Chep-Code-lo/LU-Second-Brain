import { SECOND_BRAIN_AVAILABILITY } from '../../lib/second-brain-availability'

/** Status only: rendering must not read protected data or request a grant. */
export function SecondBrainStatus() {
  const availability = SECOND_BRAIN_AVAILABILITY
  return (
    <section aria-label="Second Brain candidate status" data-product-profile={availability.profile}
      className="space-y-2 rounded-lg border border-gray-200 p-3 text-xs text-gray-700 dark:border-white/10 dark:text-gray-300">
      <h3 className="text-sm font-medium">Second Brain · Manual-first C</h3>
      <p role="status">Unavailable · Locked. Encrypted native storage is not ready.</p>
      <p>This is the development status of the new native Second Brain candidate. The existing memory controls below use the current memory system.</p>
      <dl className="space-y-1">
        <div><dt className="inline font-medium">Storage: </dt><dd className="inline">Local only is required; protected storage is unavailable.</dd></div>
        <div><dt className="inline font-medium">Authorized scope: </dt><dd className="inline">None. No native access grant is active here.</dd></div>
        <div><dt className="inline font-medium">Identity: </dt><dd className="inline">Local-device prototype only; production account ownership is not established.</dd></div>
        <div><dt className="inline font-medium">Search: </dt><dd className="inline">Semantic search is unavailable. Lexical fallback requires unlocked encrypted storage, native authorization for the selected scope and an explicit search action; it is unavailable here.</dd></div>
        <div><dt className="inline font-medium">Review: </dt><dd className="inline">Explicit user review will be required before pending knowledge is confirmed.</dd></div>
        <div><dt className="inline font-medium">GUI runtime: </dt><dd className="inline">HOLD. Candidate browser isolation is not verified.</dd></div>
      </dl>
      <p>For this candidate, automatic extraction, automatic context injection, model Dreaming, background model inference, remote memory enrichment and cloud memory sync are disabled.</p>
      <p>Opening this status section does not unlock, import or search Second Brain data.</p>
    </section>
  )
}
