// Generated API client (P2-13): uses openapi-fetch plus types generated from the server's
// OpenAPI document (api-schema.gen.ts), replacing the manual sync that let frontend types
// lag behind server changes. New code should prefer this; the legacy hand-written methods
// in api.ts remain and are migrated over time.
//
// Usage:
//   import { zwClient } from './apiClient';
//   const { data, error } = await zwClient.GET('/api/apps');
//   if (error) toast(error.error || '调用失败'); // error body shape is guaranteed by the server's { error: string } convention
//
// Command to regenerate types (run after server route changes):
//   cd app/control-rs && cargo run -- --dump-openapi > ../ui/openapi.json && cd ../ui && npx openapi-typescript openapi.json -o src/api-schema.gen.ts
import createClient from 'openapi-fetch';
import type { paths } from './api-schema.gen';

// Same 401 semantics as api.ts's req(): on session expiry redirect to the login page
// (auth probe/login endpoints excluded — callers handle those themselves).
function handleAuthFailure(status: number, path: string): void {
  const isAuthProbe = path.includes('/api/session/open') || path.includes('/api/session/whoami');
  if (status === 401 && !isAuthProbe && location.pathname !== '/login') {
    location.assign('/login');
  }
}

// Extract the URL string from fetch's input: openapi-fetch usually passes a Request object
// (whose String() in the browser is "[object Request]", useless for path checks), so prefer
// .url. Absolute URLs still contain the /api/... path segment, so the check is unaffected.
function urlOf(input: RequestInfo | URL): string {
  if (typeof input === 'string') return input;
  if (input instanceof URL) return input.href;
  const req = input as Request & { url?: string };
  return req.url ?? String(input);
}

// Factory form: tests can inject a custom Request/fetch (openapi-fetch binds
// globalThis.Request at createClient time, and the Node test environment has no Request
// implementation for relative URLs); production code uses the zwClient singleton below.
export function makeZwClient(opts: { Request?: unknown; fetch?: typeof fetch } = {}) {
  return createClient<paths>({
    baseUrl: '',
    credentials: 'same-origin',
    Request: opts.Request as never,
    fetch: async (input: RequestInfo | URL, init?: RequestInit) => {
      const res = await (opts.fetch ?? fetch)(input, init);
      // openapi-fetch returns non-2xx as error; we only add the 401 → login-page hook
      if (res.status === 401) handleAuthFailure(401, urlOf(input));
      return res;
    },
  });
}

export const zwClient = makeZwClient();

export type { paths } from './api-schema.gen';
