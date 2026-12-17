// [P2 big-file split] Pure helpers lifted out of pages/Workspace.tsx so the container keeps only wiring:
// clipboard-history colloquial labels and persona-rule text parsing. No component state, no side effects.
import type { ClipboardHistoryItem } from '../client';

/** Colloquial labels for clipboard history: the most recent is "last time", the second "the time before", earlier ones by number. */
export function historyLabel(item: ClipboardHistoryItem, items: ClipboardHistoryItem[]): string {
  const index = items.findIndex((it) => it.id === item.id);
  if (index === 0) return '上次';
  if (index === 1) return '上上次';
  return index >= 0 ? `${index} 次前` : '历史内容';
}

/**
 * Whether an explicit "send to clipboard" action should write a history entry.
 * History is intentionally independent of the VNC push result: a not-yet-connected desktop or a missing
 * noVNC textarea must not leave the history empty. Only empty text and replay ("send again") skip recording.
 */
export function shouldRecordClip(text: string, record: boolean): boolean {
  return record && !!text.trim();
}

/** Parse the "会话名||提示词" rule text (one rule per line) into structured rules, dropping blank/incomplete lines. */
export function parsePersonaRules(text: string): { name: string; prompt: string }[] {
  return text
    .split('\n')
    .map((line) => {
      const [name, ...rest] = line.split('||');
      return { name: (name || '').trim(), prompt: rest.join('||').trim() };
    })
    .filter((r) => !!r.name && !!r.prompt);
}
