// Node calls used to run the install instructions in a fresh directory.
declare module "node:child_process" {
  export function execFileSync(command: string, args: string[], options: { cwd: string; input: string }): void;
}

declare module "node:fs" {
  export function statSync(path: string): { mode: number };
}
