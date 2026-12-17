import type { JSX } from 'react';
import type { ThemeMode } from '../appearance';

// Sidebar/topbar icons: Zhiwei's own graphic language (angles + dots + steps), distinct from the feather/lucide icons of generic templates.
// Uniform 24 viewport, 2px stroke, rounded caps; restyle the whole site from here instead of scattering icons across pages.
export const Icon = {
  home: (
    <svg
      viewBox="0 0 24 24"
      width="20"
      height="20"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d="M12 3 3.5 8v11h17V8z" />
      <path d="M9 19v-6h6v6" />
      <circle cx="12" cy="9.5" r="1" fill="currentColor" stroke="none" />
    </svg>
  ),
  display: (
    <svg
      viewBox="0 0 24 24"
      width="20"
      height="20"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <rect x="3" y="4.5" width="18" height="12" rx="2" />
      <path d="M8.5 20h7" />
      <path d="M7 12.5l3-3.5 2.5 3 2-2.2 2.5 3.2" />
    </svg>
  ),
  gear: (
    <svg
      viewBox="0 0 24 24"
      width="20"
      height="20"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d="M12 2.8 20 7v10l-8 4.2L4 17V7z" />
      <path d="M8 9h8M8 12h8M8 15h8" />
      <circle cx="12" cy="12" r="1.5" fill="currentColor" stroke="none" />
    </svg>
  ),
  logout: (
    <svg
      viewBox="0 0 24 24"
      width="20"
      height="20"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d="M14 4H5v16h9" />
      <path d="M11 12h9" />
      <path d="m17 8 4 4-4 4" />
    </svg>
  ),
  collapse: (
    <svg
      viewBox="0 0 24 24"
      width="20"
      height="20"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d="M4 5h16v14H4z" />
      <path d="M10 5v14" />
      <path d="m15.5 9.5-2 2.5 2 2.5" />
    </svg>
  ),
  user: (
    <svg
      viewBox="0 0 24 24"
      width="16"
      height="16"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d="M12 3.5 18 7v4c0 4-2.6 6.8-6 9-3.4-2.2-6-5-6-9V7z" />
      <circle cx="12" cy="10" r="2.2" />
    </svg>
  ),
  navside: (
    <svg
      viewBox="0 0 24 24"
      width="20"
      height="20"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d="M4 5h16v14H4z" />
      <path d="M9 5v14" />
      <path d="M12.5 9h4.5M12.5 14h4.5" />
    </svg>
  ),
  menu: (
    <svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round">
      <path d="M4 7h16M4 13h16M4 19h10" />
    </svg>
  ),
};

// Tri-state theme icon: auto = half-light/half-dark circle (follows the system), light = sun, dark = crescent moon.
// Same stroke as the site-wide linear icons: 24 grid, 2px stroke, rounded caps.
export const themeIcon: Record<ThemeMode, JSX.Element> = {
  auto: (
    <svg
      viewBox="0 0 24 24"
      width="20"
      height="20"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <circle cx="12" cy="12" r="8.5" />
      <path d="M12 3.5v17" opacity="0.55" />
      <path d="M12 3.5a8.5 8.5 0 0 1 0 17Z" fill="currentColor" stroke="none" opacity="0.85" />
    </svg>
  ),
  light: (
    <svg
      viewBox="0 0 24 24"
      width="20"
      height="20"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <circle cx="12" cy="12" r="4" />
      <path d="M12 2.5v2M12 19.5v2M2.5 12h2M19.5 12h2M5 5l1.4 1.4M17.6 17.6 19 19M19 5l-1.4 1.4M6.4 17.6 5 19" />
    </svg>
  ),
  dark: (
    <svg
      viewBox="0 0 24 24"
      width="20"
      height="20"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d="M20 14.5A8.5 8.5 0 0 1 9.5 4a8.5 8.5 0 1 0 10.5 10.5Z" />
      <path d="M17.5 4.5l.4 1.1 1.1.4-1.1.4-.4 1.1-.4-1.1-1.1-.4 1.1-.4z" fill="currentColor" stroke="none" />
    </svg>
  ),
};
