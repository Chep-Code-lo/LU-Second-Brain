/** Source-level candidate availability. This is not live native telemetry.
 * No renderer flag or persisted setting can unlock the new native repository.
 * Replace this contract only after the corresponding native gates are proven.
 */
export interface SecondBrainAvailability {
  readonly profile: 'MANUAL_FIRST_C'
  readonly access: 'unavailable'
  readonly storage: 'local-only-required'
  readonly encryption: 'not-ready'
  readonly lock: 'locked'
  readonly authorizedScope: null
  readonly identity: 'local-device-prototype-only'
  readonly semanticSearch: 'unavailable'
  readonly lexicalFallback: 'unavailable-until-native-unlock-and-scope-authorization'
  readonly review: 'explicit-user-review-required'
  readonly automaticExtraction: 'disabled'
  readonly automaticContextInjection: 'disabled'
  readonly modelDreaming: 'disabled'
  readonly backgroundInference: 'disabled'
  readonly remoteEnrichment: 'disabled'
  readonly cloudSync: 'disabled'
  readonly guiRuntime: 'hold'
}

export const SECOND_BRAIN_AVAILABILITY: Readonly<SecondBrainAvailability> = Object.freeze({
  profile: 'MANUAL_FIRST_C',
  access: 'unavailable',
  storage: 'local-only-required',
  encryption: 'not-ready',
  lock: 'locked',
  authorizedScope: null,
  identity: 'local-device-prototype-only',
  semanticSearch: 'unavailable',
  lexicalFallback: 'unavailable-until-native-unlock-and-scope-authorization',
  review: 'explicit-user-review-required',
  automaticExtraction: 'disabled',
  automaticContextInjection: 'disabled',
  modelDreaming: 'disabled',
  backgroundInference: 'disabled',
  remoteEnrichment: 'disabled',
  cloudSync: 'disabled',
  guiRuntime: 'hold',
})
