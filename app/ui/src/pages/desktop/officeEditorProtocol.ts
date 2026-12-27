// 内置 Office 编辑器（ranuts/document 静态站点，/editor）iframe 嵌入协议。
// 协议文档：https://github.com/ranuts/document/blob/main/docs/embed-api.md
// 约定：父页面（/file-view）负责鉴权与文件读取，编辑器只管编辑；
// document:open-buffer 注入字节，document:saved 返回编辑后 File，由父页面写回面板接口。

export type EditorCommand = 'document:save' | 'document:get-state' | 'document:set-readonly';
export type EditorEventType =
  | 'document:ready'
  | 'document:opened'
  | 'document:saved'
  | 'document:error'
  | 'document:dirty-changed'
  | 'document:state'
  | 'document:readonly-changed';

export interface EditorEvent {
  type: EditorEventType;
  payload?: {
    dirty?: boolean;
    message?: string;
    fileName?: string;
    file?: Blob;
  };
}

/** 编辑器 iframe 静态地址（面板同源 /editor，由后端 editor_entry 提供；embed=1 强制嵌入模式，否则会跳转自家落地页）。 */
export const EDITOR_IFRAME_SRC = '/editor?embed=1';

/** 构造一条发给编辑器的 postMessage 命令（带 id 便于配对响应）。 */
export function makeCommand(
  type: string,
  payload: Record<string, unknown> = {},
  id = `${Date.now()}-${Math.random().toString(16).slice(2)}`,
): { id: string; type: string; payload: Record<string, unknown> } {
  return { id, type, payload };
}

/** 判断一条 message 是否为编辑器事件（type 以 document: 开头）。 */
export function isEditorEvent(data: unknown): data is EditorEvent {
  return (
    typeof data === 'object' &&
    data !== null &&
    typeof (data as EditorEvent).type === 'string' &&
    (data as EditorEvent).type.startsWith('document:')
  );
}
