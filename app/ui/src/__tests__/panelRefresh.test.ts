// 「同版本快照刷新」前端行为：新面板走 /api/admin/panel/refresh；旧面板 404 自动降级到
// 一次性引导 tag（旧 guard 放行、拉同一份新镜像），用户无需敲任何命令。
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api } from '../client';

const fetchMock = vi.fn();

beforeEach(() => {
  fetchMock.mockReset();
  vi.stubGlobal('location', { pathname: '/admin', assign: vi.fn() });
  vi.stubGlobal('fetch', fetchMock);
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe('panelRefresh', () => {
  it('新面板：调用 /api/admin/panel/refresh 并返回 changed=false（镜像无变化不重启）', async () => {
    fetchMock.mockResolvedValueOnce(
      new Response(
        JSON.stringify({ ok: true, target: 'ghcr.io/sunnymoremore/zhiwei-panel:1.3.0-snapshot', message: '已是最新', changed: false }),
        {
          status: 200,
        },
      ),
    );
    const r = await api.panelRefresh();
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(fetchMock.mock.calls[0][0]).toBe('/api/admin/panel/refresh');
    expect(r.changed).toBe(false);
  });

  it('旧面板 404：自动降级为 refresh-bootstrap 一次性引导（无需命令）', async () => {
    fetchMock.mockResolvedValueOnce(new Response('{}', { status: 404 })).mockResolvedValueOnce(
      new Response(
        JSON.stringify({ ok: true, target: 'ghcr.io/sunnymoremore/zhiwei-panel:refresh-bootstrap', message: '已开始', changed: true }),
        {
          status: 200,
        },
      ),
    );
    const r = await api.panelRefresh();
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(fetchMock.mock.calls[1][0]).toBe('/api/admin/panel/upgrade');
    expect(JSON.parse(fetchMock.mock.calls[1][1].body)).toEqual({ target: 'refresh-bootstrap' });
    expect(r.changed).toBe(true);
  });
});
