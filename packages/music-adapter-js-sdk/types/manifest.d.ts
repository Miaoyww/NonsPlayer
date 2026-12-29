import type {
  AdapterSettingsDefinition,
  LoginMethod,
  ResourceProviderDescriptor,
  SourceDescriptor
} from './music.js'

export interface AdapterAuthor {
  name: string
  link?: string
}

export interface AdapterPermissions {
  /** Deprecated compatibility field; clocks & secure random are always available. */
  system?: boolean
  state: boolean
  credentials: boolean
}

export interface SourceAdapterManifest {
  version?: string
  authors?: AdapterAuthor[]
  repository?: string | null
  descriptor: SourceDescriptor
  settings?: AdapterSettingsDefinition
  connectionMethods?: LoginMethod[]
  permissions: AdapterPermissions
}

export interface ResourceProviderManifest {
  version?: string
  authors?: AdapterAuthor[]
  repository?: string | null
  resourceProvider: ResourceProviderDescriptor
  settings?: AdapterSettingsDefinition
  permissions: AdapterPermissions & { credentials: false }
}

export type AdapterManifest = SourceAdapterManifest | ResourceProviderManifest
