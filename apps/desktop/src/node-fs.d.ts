// The app does not depend on @types/node; troubleshooting.test.ts reads a doc with this one call.
declare module "node:fs" {
  export function readFileSync(path: string, encoding: "utf8"): string;
}
