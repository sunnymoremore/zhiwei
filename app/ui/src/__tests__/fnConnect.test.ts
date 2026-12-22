import { describe, expect, it } from 'vitest';
import { desktopDomainFrom, isAppTunnelHost, isFnosHost } from '../pages/fnConnect';

describe('fnConnect host classification', () => {
  it('desktop main domain proxies the whole gateway (valid deep-link target)', () => {
    expect(isFnosHost('zx6658.FNOS.net')).toBe(true);
    expect(isAppTunnelHost('zx6658.fnos.net')).toBe(false);
  });
  it('flags panel app tunnel subdomains as unusable', () => {
    expect(isAppTunnelHost('863e361d473e-0.zx6658.fnos.net')).toBe(true);
  });
  it('derives desktop domain from tunnel subdomain', () => {
    expect(desktopDomainFrom('863e361d473e-0.zx6658.fnos.net')).toBe('zx6658.fnos.net');
    expect(desktopDomainFrom('zx6658.fnos.net')).toBe('zx6658.fnos.net');
  });
  it('non-fnos hosts are not tunnels and derive empty desktop domain', () => {
    expect(isAppTunnelHost('192.168.31.160')).toBe(false);
    expect(isFnosHost('nas.lan')).toBe(false);
    expect(desktopDomainFrom('192.168.31.160')).toBe('');
  });
});
