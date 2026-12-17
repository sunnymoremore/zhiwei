// 浏览器侧 codec：createImageBitmap 优先、<img> 兜底，canvas 编码。
import type { DecodedClipboardImage, ImageCodec } from './fit';

interface BrowserImage extends DecodedClipboardImage {
  source: CanvasImageSource;
}

async function decodeViaBitmap(blob: Blob): Promise<BrowserImage> {
  const bitmap = await createImageBitmap(blob);
  return {
    width: bitmap.width,
    height: bitmap.height,
    source: bitmap,
    close: () => bitmap.close(),
  };
}

async function decodeViaElement(blob: Blob): Promise<BrowserImage> {
  const url = URL.createObjectURL(blob);
  try {
    const el = new Image();
    el.src = url;
    await el.decode();
    return {
      width: el.naturalWidth,
      height: el.naturalHeight,
      source: el,
      close: () => URL.revokeObjectURL(url),
    };
  } catch {
    URL.revokeObjectURL(url);
    throw new Error('无法读取这张图片，请改用「文件」功能发送');
  }
}

async function paint(img: BrowserImage, width: number, height: number, type: string, quality?: number): Promise<Blob> {
  // 优先 OffscreenCanvas：convertToBlob 直接返回 Promise、部分浏览器把编码放到非主线程，
  // 大图粘贴时主线程不卡；不支持（旧 Safari 等）则回落到 DOM canvas + toBlob 回调。
  if (typeof OffscreenCanvas === 'function') {
    try {
      const oc = new OffscreenCanvas(width, height);
      const octx = oc.getContext('2d');
      if (octx) {
        octx.imageSmoothingEnabled = true;
        octx.imageSmoothingQuality = 'high';
        if (type === 'image/jpeg') {
          octx.fillStyle = '#fff'; // JPEG 无 alpha，铺白底避免透明区变黑
          octx.fillRect(0, 0, width, height);
        }
        octx.drawImage(img.source, 0, 0, width, height);
        return await oc.convertToBlob({ type, quality });
      }
    } catch {
      /* OffscreenCanvas 不可用或编码失败，落到下面的 DOM canvas 兜底 */
    }
  }
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext('2d');
  if (!ctx) throw new Error('浏览器不支持图片压缩，请改用「文件」功能发送');
  ctx.imageSmoothingEnabled = true;
  ctx.imageSmoothingQuality = 'high';
  if (type === 'image/jpeg') {
    ctx.fillStyle = '#fff'; // JPEG has no alpha; a white background keeps transparent areas from turning black
    ctx.fillRect(0, 0, width, height);
  }
  ctx.drawImage(img.source, 0, 0, width, height);
  return new Promise((resolve, reject) => {
    canvas.toBlob((result) => (result ? resolve(result) : reject(new Error('图片压缩失败，请改用「文件」功能发送'))), type, quality);
  });
}

export const clientImageCodec: ImageCodec<BrowserImage> = {
  async decode(blob) {
    if (typeof createImageBitmap === 'function') {
      try {
        return await decodeViaBitmap(blob);
      } catch {
        // some formats are rejected by createImageBitmap; fall back to <img>
      }
    }
    return decodeViaElement(blob);
  },
  encode: (img, width, height, type, quality) => paint(img, width, height, type, quality),
};
