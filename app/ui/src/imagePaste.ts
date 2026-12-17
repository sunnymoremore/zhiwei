// 粘贴图片管线入口：策略（fit）、浏览器 codec、重试三段各自成模块，此处集中再导出维持既有导入路径。
export * from './paste/fit';
export { clientImageCodec } from './paste/browserCodec';
export { shouldRetryCompressed, pasteImageWithFallback, type ImagePasteFailure } from './paste/retry';
