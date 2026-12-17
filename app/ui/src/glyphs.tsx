// Export layer for the site-wide linear icons.
// Shape data and the render shell live in assets/glyphs.tsx; this file only binds "semantic component name -> asset key",
// so each icon does not need its own <svg> template. To add an icon: register it in LINE_SHAPES, then export one binding from here.
import { LineGlyph, type IconProps } from './assets/glyphs.js';

const bind = (key: string) => (props: IconProps) => <LineGlyph name={key} {...props} />;

// Navigation and general actions
export const IcPlus = bind('plus');
export const IcChevronRight = bind('chevronRight');
export const IcChevronDown = bind('chevronDown');
export const IcCheck = bind('check');
export const IcClose = bind('close');
export const IcAlert = bind('alert');
export const IcShield = bind('shield');
export const IcSettings = bind('settings');
export const IcRestart = bind('restart');
export const IcSearch = bind('search');
export const IcTrash = bind('trash');
export const IcEye = bind('eye');
export const IcExternal = bind('external');
export const IcBell = bind('bell');
export const IcBolt = bind('bolt');
export const IcTouch = bind('touch');

// Desktop and account
export const IcMonitor = bind('monitor');
export const IcUsers = bind('users');
export const IcFolder = bind('folder');
export const IcKeyboard = bind('keyboard');
export const IcClipboard = bind('clipboard');

// Media and transfer
export const IcVolume = bind('volume');
export const IcVolumeOff = bind('volumeOff');
export const IcMic = bind('mic');
export const IcImage = bind('image');
export const IcUpload = bind('upload');
export const IcDownload = bind('download');

// File types
export const IcFile = bind('file');
export const IcVideo = bind('video');
export const IcAudio = bind('audio');
export const IcArchive = bind('archive');
