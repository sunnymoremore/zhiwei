/**
 * PWA auto-update: after a service worker takes over, if an old SW was already controlling
 * the page before the takeover, this is a version update (not a first install) — reload
 * once automatically so the new assets take effect. First installs do not reload, to
 * avoid interrupting what the user is doing.
 */
export function enableSelfReloadOnUpdate(): void {
  if (!('serviceWorker' in navigator)) return;

  const wasControlled = Boolean(navigator.serviceWorker.controller);
  let reloaded = false;
  navigator.serviceWorker.addEventListener('controllerchange', () => {
    if (reloaded || !wasControlled) return;
    reloaded = true;
    window.location.reload();
  });
}
