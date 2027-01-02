// The web client's typecheck lists only the Vite types. The sweep and the
// front walk write pictures from the test process. These are the few calls
// they make; they are not a second set of Node's types.

declare module "node:fs" {
  export function existsSync(path: string): boolean;
  export function mkdirSync(path: string, options?: { recursive?: boolean }): void;
  export function readFileSync(path: string, encoding: "utf8"): string;
  export function writeFileSync(path: string, data: string): void;
}

declare module "node:os" {
  export function homedir(): string;
}

declare module "node:path" {
  export function dirname(path: string): string;
  export function join(...parts: string[]): string;
  export function resolve(...parts: string[]): string;
}

// The test process. The web client's typecheck does not list Node's types.
declare const process: { cwd(): string; env: { [name: string]: string | undefined } };
