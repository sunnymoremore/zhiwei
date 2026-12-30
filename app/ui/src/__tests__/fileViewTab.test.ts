// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { openFileViewInNewTab } from '../pages/desktop/filePreviewUrl';

describe('file-view new tab', () => {
  it('opens /file-view with rel=opener so the editor can hand back the desktop on close', () => {
    const clicks: HTMLAnchorElement[] = [];
    const origClick = HTMLAnchorElement.prototype.click;
    HTMLAnchorElement.prototype.click = function () {
      clicks.push(this);
    };
    try {
      openFileViewInNewTab('abc', '季报.docx', 'desktop');
      expect(clicks.length).toBe(1);
      expect(clicks[0].target).toBe('_blank');
      expect(clicks[0].rel).toBe('opener');
      expect(clicks[0].href).toContain('/file-view?app=abc');
    } finally {
      HTMLAnchorElement.prototype.click = origClick;
    }
  });
});
