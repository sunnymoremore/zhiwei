// Tests for apiClient (P2-13 generated client): mock fetch verifies that ① the paths types match the real OpenAPI endpoints;
// ② the 401 -> login page redirect behaves the same as req() (probe endpoints excluded). No real server needed.
// No jsdom: node environment + stubbed location; Request is a lightweight stand-in (Node's undici Request rejects relative paths).
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { makeZwClient } from '../apiClient';

const fetchMock = vi.fn();

// openapi-fetch binds globalThis.Request inside createClient and calls new Request(relativePath);
// Node's undici Request rejects relative paths (browsers allow them), so tests use a stand-in that only records the url as an equivalent simulation.
class FakeRequest {
  url: string;
  init: RequestInit;
  constructor(input: string | URL | FakeRequest, init?: RequestInit) {
    this.url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
    this.init = init ?? {};
  }
}

// location does not exist in the node test environment, so stub it per case (apiClient's 401 handling reads location.pathname/assign)
type FakeLocation = { pathname: string; assign: ReturnType<typeof vi.fn> };
const stubLocation = (pathname: string): FakeLocation => {
  const loc: FakeLocation = { pathname, assign: vi.fn() };
  vi.stubGlobal('location', loc);
  return loc;
};

beforeEach(() => {
  fetchMock.mockReset();
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe('zwClient', () => {
  it('GET /api/apps 走同源 fetch 并解析成功响应', async () => {
    fetchMock.mockResolvedValueOnce(new Response(JSON.stringify({ instances: [] }), { status: 200 }));
    const client = makeZwClient({ Request: FakeRequest, fetch: fetchMock as unknown as typeof fetch });
    const { data, error } = await client.GET('/api/apps');
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [input] = fetchMock.mock.calls[0];
    const req = input as FakeRequest;
    expect(req.url).toBe('/api/apps');
    // credentials is a Request constructor option (openapi-fetch passes it via new Request(url, {credentials}))
    expect(req.init.credentials).toBe('same-origin');
    expect(error).toBeUndefined();
    expect(data).toEqual({ instances: [] });
  });

  it('非 2xx 返回 error（形状 {error}）且不触发跳转', async () => {
    fetchMock.mockResolvedValueOnce(new Response(JSON.stringify({ error: '应用不存在' }), { status: 404 }));
    const loc = stubLocation('/i/abc');
    const client = makeZwClient({ Request: FakeRequest, fetch: fetchMock as unknown as typeof fetch });
    const { data, error } = await client.GET('/api/apps');
    expect(data).toBeUndefined();
    expect(error).toEqual({ error: '应用不存在' });
    expect(loc.assign.mock.calls.length).toBe(0);
  });

  it('普通接口 401 时回登录页', async () => {
    fetchMock.mockResolvedValueOnce(new Response('{}', { status: 401 }));
    const loc = stubLocation('/i/abc');
    const client = makeZwClient({ Request: FakeRequest, fetch: fetchMock as unknown as typeof fetch });
    await client.GET('/api/apps');
    expect(loc.assign).toHaveBeenCalledWith('/login');
  });
});
