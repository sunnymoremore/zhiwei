// 原图优先、失败再压缩的上传重试策略。
import { clipboardImageNeedsResize } from './fit';

export interface ImagePasteFailure {
  status?: number;
  code?: string;
  kind?: 'network' | 'timeout';
}

const RETRYABLE_CODES = new Set(['png_too_big', 'clipboard_stuck']);

/** No retry on timeout: a large image has already waited long on a slow link; re-uploading only makes it worse — suggest "files" instead. */
export function shouldRetryCompressed(failure: ImagePasteFailure | undefined): boolean {
  if (!failure) return false;
  return failure.status === 413 || (!!failure.code && RETRYABLE_CODES.has(failure.code)) || failure.kind === 'network';
}

export async function pasteImageWithFallback(
  file: Blob,
  upload: (b: Blob) => Promise<unknown>,
  fit: (b: Blob) => Promise<Blob>,
  onCompressing?: () => void,
): Promise<{ compressed: boolean }> {
  try {
    await upload(file);
    return { compressed: false };
  } catch (error) {
    const failure = error as ImagePasteFailure | undefined;
    // Already within budget (or a GIF): compressing further would not shrink it; surface the original error to the caller
    if (!clipboardImageNeedsResize(file) || !shouldRetryCompressed(failure)) throw error;
    onCompressing?.();
    await upload(await fit(file));
    return { compressed: true };
  }
}
