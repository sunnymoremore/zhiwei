// Split out of Admin.tsx (P1-7).
import { IcCheck } from '../../glyphs';

export function ChipMultiSelect({
  options,
  selected,
  onToggle,
  empty,
}: {
  options: { id: string; label: string }[];
  selected: Set<string>;
  onToggle: (id: string) => void;
  empty: string;
}) {
  if (options.length === 0) return <div className="muted small">{empty}</div>;
  return (
    <div className="chip-row chip-row-pick">
      {options.map((o) => (
        <button
          type="button"
          key={o.id}
          className={'chip chip-toggle' + (selected.has(o.id) ? ' on' : '')}
          aria-pressed={selected.has(o.id)}
          onClick={() => onToggle(o.id)}
        >
          <span className="chip-box" aria-hidden="true">
            {selected.has(o.id) && <IcCheck size={12} />}
          </span>
          {o.label}
        </button>
      ))}
    </div>
  );
}
