// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { EDITOR_IFRAME_SRC, isEditorEvent, makeCommand } from '../pages/desktop/officeEditorProtocol';
import { officeEditorEnabled, setOfficeEditorEnabled } from '../pages/desktop/OfficeEditorCard';

describe('office editor embed protocol', () => {
  it('builds commands with unique ids and payload passthrough', () => {
    const c1 = makeCommand('document:save');
    expect(c1.type).toBe('document:save');
    expect(c1.payload).toEqual({});
    const c2 = makeCommand('document:open-buffer', { fileName: 'a.xlsx', buffer: new ArrayBuffer(4) }, 'id-1');
    expect(c2.id).toBe('id-1');
    expect((c2.payload as { fileName: string }).fileName).toBe('a.xlsx');
    expect(c1.id).not.toBe(c2.id);
  });

  it('recognizes editor events and rejects foreign messages', () => {
    expect(isEditorEvent({ type: 'document:ready' })).toBe(true);
    expect(isEditorEvent({ type: 'document:saved', payload: { dirty: false } })).toBe(true);
    expect(isEditorEvent({ type: 'webpackOk' })).toBe(false);
    expect(isEditorEvent(null)).toBe(false);
    expect(isEditorEvent('hello')).toBe(false);
    expect(isEditorEvent({})).toBe(false);
  });

  it('iframe src is same-origin editor route', () => {
    expect(EDITOR_IFRAME_SRC).toBe('/editor?embed=1');
  });

  it('enable toggle persists to localStorage', () => {
    setOfficeEditorEnabled(false);
    expect(officeEditorEnabled()).toBe(false);
    setOfficeEditorEnabled(true);
    expect(officeEditorEnabled()).toBe(true);
  });
});
