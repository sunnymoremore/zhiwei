// 首屏前置好主题，避免亮/暗闪烁。auto/light/dark；缺省 auto（CSS 用 prefers-color-scheme 决定）。
// 外置为独立文件（而非内联 <script>）：这样内容安全策略可以禁止内联脚本，不必放开 'unsafe-inline'。
try {
  var t = localStorage.getItem('zhiwei_theme');
  document.documentElement.dataset.theme = t === 'light' || t === 'dark' ? t : 'auto';
} catch (e) {
  document.documentElement.dataset.theme = 'auto';
}
