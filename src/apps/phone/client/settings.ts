/** What makes one build of this client different from the other
 *  (`xl/settings.json`, `plus/settings.json`). */
export interface Settings {
  readonly name: string;
  readonly id: string;
  readonly version: string;
  readonly build: number;
  readonly door: {
    /** This build always opens this host. */
    readonly own?: string;
    /** This build asks; a workspace of the service is a name under this host. */
    readonly ask?: string;
  };
}
