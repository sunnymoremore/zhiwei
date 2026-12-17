import { useEffect, useRef } from 'react';

export interface PollingOptions {
  /** When false, no polling (zero overhead while the panel is closed / switching apps). Default true */
  enabled?: boolean;
  /** Whether to continue while the page is hidden. Default false: background tabs skip the API, and one catch-up run happens immediately on becoming visible */
  runWhenHidden?: boolean;
  /** Whether to run once immediately when enabled. Default false (most callers fetch once themselves) */
  immediate?: boolean;
}

/** Whether polling was cleaned up / restarted after this tick began (app switch, panel closed). When true, a completion belongs to the "previous context" and should be discarded */
export type StaleCheck = () => boolean;

/**
 * Unified polling: replaces the setInterval + document.hidden checks scattered everywhere.
 * - Pauses while the page is hidden; runs one catch-up immediately on becoming visible (fresh data on return, no waiting for the next cycle)
 * - Skips a tick if the previous one has not returned yet: slow APIs no longer pile up calls
 * - Cleans up the timer on unmount or argument change; callers can use isStale() to discard late completions
 * - Always calls the latest fn (via ref), so it does not need to go into dependency arrays
 *
 * Errors thrown by fn itself are swallowed here — matching the earlier per-caller empty catches; callers that need error handling should try/catch inside fn.
 */
export function usePolling(fn: (isStale: StaleCheck) => Promise<void> | void, intervalMs: number, opts: PollingOptions = {}): void {
  const { enabled = true, runWhenHidden = false, immediate = false } = opts;
  const fnRef = useRef(fn);
  fnRef.current = fn;

  useEffect(() => {
    if (!enabled) return;
    let inFlight = false;
    let epoch = 0; // incremented on every cleanup; recorded at tick start and checked afterward to detect staleness
    const tick = async () => {
      if (!runWhenHidden && document.hidden) return;
      if (inFlight) return;
      inFlight = true;
      const mine = epoch;
      try {
        await fnRef.current(() => mine !== epoch);
      } catch {
        /* ignore: callers decide how to handle their own errors */
      } finally {
        inFlight = false;
      }
    };
    if (immediate) void tick();
    const timer = window.setInterval(() => void tick(), intervalMs);
    const onVisible = () => {
      if (!document.hidden) void tick();
    };
    if (!runWhenHidden) document.addEventListener('visibilitychange', onVisible);
    return () => {
      epoch++;
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, [enabled, intervalMs, runWhenHidden, immediate]);
}
