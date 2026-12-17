// 压缩策略核心：预算判定 + 迭代收敛。与运行环境无关（codec 依赖注入），可独立单测。
export const PASTE_IMAGE_BUDGET = 900_000; // server limit is 1,000,000, leaving headroom
const CANVAS_AREA_LIMIT = 16_000_000; // Safari caps canvas area at about 16.7M pixels
const MAX_ENCODE_TRIES = 8;
const JPEG_QUALITY_FIRST = 0.9;
const JPEG_QUALITY_LOW = 0.8;
const SHRINK_CEILING = 0.9; // shrink to at most 90% per round to guarantee convergence
const SIZE_MARGIN = 0.95;

export interface DecodedClipboardImage {
  width: number;
  height: number;
  close(): void;
}

/** Codec dependency injection: browsers use createImageBitmap + canvas; tests can swap in fakes that only verify the scaling strategy. */
export interface ImageCodec<D extends DecodedClipboardImage = DecodedClipboardImage> {
  decode(blob: Blob): Promise<D>;
  encode(img: D, width: number, height: number, type: string, quality?: number): Promise<Blob>;
}

export interface FitResult {
  blob: Blob;
  resized: boolean;
  width?: number;
  height?: number;
}

function mimeOf(blob: Blob): string {
  return (blob.type || '').toLowerCase();
}

function isAnimatedGif(blob: Blob): boolean {
  return mimeOf(blob) === 'image/gif';
}

export function clipboardImageNeedsResize(file: Blob, budget = PASTE_IMAGE_BUDGET): boolean {
  return file.size > budget && !isAnimatedGif(file);
}

function outputMime(source: string): string {
  return source === 'image/jpeg' ? 'image/jpeg' : 'image/png';
}

/** PNG size is roughly proportional to pixel count, so one step estimates near the target; JPEG first leans on the quality factor, then on dimensions. */
function firstScale(file: Blob, mime: string, width: number, height: number, budget: number): number {
  const areaScale = Math.min(1, Math.sqrt(CANVAS_AREA_LIMIT / (width * height)));
  if (mime !== 'image/png' || file.size <= 0) return areaScale;
  return Math.min(areaScale, Math.sqrt(budget / file.size) * SIZE_MARGIN);
}

function shrinkMore(scale: number, encodedSize: number, budget: number): number {
  const ratio = encodedSize > 0 ? Math.sqrt(budget / encodedSize) * SIZE_MARGIN : SHRINK_CEILING;
  return scale * Math.min(SHRINK_CEILING, ratio);
}

// 照片先降一档质量（肉眼几乎无差），仍超标才缩尺寸。
function dropQualityFirst(outType: string, quality: number | undefined): boolean {
  return outType === 'image/jpeg' && quality !== undefined && quality > JPEG_QUALITY_LOW;
}

// 单轮候选：按当前 scale 编码一版，返回「是否达标」；达标时回填实际尺寸。
async function encodeCandidate<D extends DecodedClipboardImage>(
  codec: ImageCodec<D>,
  img: D,
  width: number,
  height: number,
  scale: number,
  outType: string,
  quality: number | undefined,
  budget: number,
): Promise<{ ok: boolean; size: number; tw: number; th: number; blob: Blob }> {
  const tw = Math.max(1, Math.round(width * scale));
  const th = Math.max(1, Math.round(height * scale));
  const blob = await codec.encode(img, tw, th, outType, quality);
  return { ok: blob.size <= budget, size: blob.size, tw, th, blob };
}

export async function fitPasteImage<D extends DecodedClipboardImage>(
  file: Blob,
  codec: ImageCodec<D>,
  budget = PASTE_IMAGE_BUDGET,
): Promise<FitResult> {
  if (!clipboardImageNeedsResize(file, budget)) return { blob: file, resized: false };

  const mime = mimeOf(file);
  const outType = outputMime(mime);
  const decoded = await codec.decode(file);
  try {
    const { width, height } = decoded;
    if (!(width > 0 && height > 0)) throw new Error('图片尺寸无效');
    let scale = firstScale(file, mime, width, height, budget);
    let quality: number | undefined = outType === 'image/jpeg' ? JPEG_QUALITY_FIRST : undefined;

    for (let attempt = 0; attempt < MAX_ENCODE_TRIES; attempt++) {
      const got = await encodeCandidate(codec, decoded, width, height, scale, outType, quality, budget);
      if (got.ok) return { blob: got.blob, resized: true, width: got.tw, height: got.th };

      if (dropQualityFirst(outType, quality)) {
        quality = JPEG_QUALITY_LOW;
        continue;
      }
      scale = shrinkMore(scale, got.size, budget);
    }
  } finally {
    decoded.close();
  }
  throw new Error('图片太大，压缩后仍超过 1MB：请改用「文件」功能发送原图');
}
