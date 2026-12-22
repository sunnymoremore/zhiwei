import { describe, expect, it } from 'vitest';
import { decodeTextPreserving, encodeTextPreserving, openModeLabel, openModes, previewKind } from '../pages/desktopUtils';
import { buildFileViewUrl, buildInlineUrl, shouldOpenFileViewInNewTab } from '../pages/desktop/filePreviewUrl';

describe('previewKind', () => {
  it('classifies previewable types by extension', () => {
    expect(previewKind('photo.PNG')).toBe('image');
    expect(previewKind('notes.md')).toBe('text');
    expect(previewKind('data.json')).toBe('text');
    expect(previewKind('manual.pdf')).toBe('pdf');
    expect(previewKind('report.DOCX')).toBe('office');
    expect(previewKind('sheet.xlsx')).toBe('office');
    expect(previewKind('slides.pptx')).toBe('office');
    expect(previewKind('clip.mp4')).toBe('video');
    expect(previewKind('song.mp3')).toBe('audio');
    expect(previewKind('archive.zip')).toBe('none');
  });
});

describe('openModes', () => {
  it('maps multi-mode types with default first', () => {
    expect(openModes('README.md')).toEqual(['render', 'text']);
    expect(openModes('index.html')).toEqual(['web', 'text']);
    expect(openModes('page.htm')).toEqual(['web', 'text']);
    expect(openModes('logo.svg')).toEqual(['view', 'text']);
  });

  it('maps single-mode types', () => {
    expect(openModes('code.py')).toEqual(['text']);
    expect(openModes('report.docx')).toEqual(['view']);
    expect(openModes('photo.png')).toEqual(['view']);
    expect(openModes('video.mp4')).toEqual(['view']);
    expect(openModes('blob.bin')).toEqual([]);
  });

  it('labels every mode', () => {
    expect(openModeLabel('render')).toBe('渲染');
    expect(openModeLabel('web')).toBe('网页');
    expect(openModeLabel('text')).toBe('文本');
    expect(openModeLabel('view')).toBe('预览');
  });
});

describe('file preview URLs', () => {
  it('adds inline=1 to download endpoints without clobbering existing query', () => {
    expect(buildInlineUrl('/api/apps/abc/export-file?name=a.pdf')).toBe('/api/apps/abc/export-file?name=a.pdf&inline=1');
  });

  it('builds full-page /file-view URLs and decides when to open a new tab', () => {
    expect(buildFileViewUrl('abc', '季报.docx', 'shared')).toBe('/file-view?app=abc&name=%E5%AD%A3%E6%8A%A5.docx&scope=shared');
    expect(shouldOpenFileViewInNewTab('office', 1024)).toBe(true);
    expect(shouldOpenFileViewInNewTab('pdf', 40 * 1024 * 1024)).toBe(true);
    expect(shouldOpenFileViewInNewTab('pdf', 1024)).toBe(false);
    expect(shouldOpenFileViewInNewTab('text', 1024)).toBe(false);
    expect(shouldOpenFileViewInNewTab('none', 1024)).toBe(false);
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
