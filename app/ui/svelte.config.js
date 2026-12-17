import { vitePreprocess } from '@sveltejs/vite-plugin-svelte';

// P7：Svelte 组件用 TS 编写，vitePreprocess 负责把 <script lang="ts"> 转成 JS。
// 与 Vite 共用同一份配置，dev/build/vitest 三条链路行为一致。
export default {
  preprocess: vitePreprocess(),
};
