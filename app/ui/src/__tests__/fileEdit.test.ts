import { describe, expect, it } from 'vitest';
import { decodeTextPreserving, encodeTextPreserving, previewKind } from '../pages/desktopUtils';

describe('previewKind', () => {
  it('classifies previewable types by extension', () => {
    expect(previewKind('photo.PNG')).toBe('image');
    expect(previewKind('notes.md')).toBe('text');
    expect(previewKind('data.json')).toBe('text');
    expect(previewKind('manual.pdf')).toBe('pdf');
    expect(previewKind('clip.mp4')).toBe('video');
    expect(previewKind('song.mp3')).toBe('audio');
    expect(previewKind('archive.zip')).toBe('none');
  });
});

describe('decodeTextPreserving / encodeTextPreserving', () => {
  it('preserves UTF-8 LF text verbatim', async () => {
    const original = 'hello\n世界\n';
    const d = decodeTextPreserving(new TextEncoder().encode(original).buffer);
    expect(d.encoding).toBe('utf-8');
    expect(d.editable).toBe(true);
    expect(d.lineEnding).toBe('LF');
    expect(d.bom).toBe(false);
    expect(d.text).toBe(original);
    expect(new TextDecoder().decode(await encodeTextPreserving(d.text, d).arrayBuffer())).toBe(original);
  });

  it('preserves CRLF and BOM on round-trip', async () => {
    const bytes = new Uint8Array([0xef, 0xbb, 0xbf, ...new TextEncoder().encode('a\r\nb\r\n')]);
    const d = decodeTextPreserving(bytes.buffer);
    expect(d.bom).toBe(true);
    expect(d.lineEnding).toBe('CRLF');
    expect(d.text).toBe('a\nb\n');
    const out = new Uint8Array(await encodeTextPreserving(d.text, d).arrayBuffer());
    expect(Array.from(out.slice(0, 3))).toEqual([0xef, 0xbb, 0xbf]);
    expect(new TextDecoder().decode(out.slice(3))).toBe('a\r\nb\r\n');
  });

  it('falls back to GB18030 read-only preview without corrupting encoding', () => {
    // GBK 编码的「中文」
    const gbk = new Uint8Array([0xd6, 0xd0, 0xce, 0xc4]);
    const d = decodeTextPreserving(gbk.buffer);
    expect(d.encoding).toBe('gb18030');
    expect(d.editable).toBe(false);
    expect(d.text).toBe('中文');
  });

  it('rejects binary content containing NUL', () => {
    expect(() => decodeTextPreserving(new Uint8Array([0x61, 0x00, 0x62]).buffer)).toThrow('二进制');
  });
});
