<!-- P7：对齐 React 版 PasswordInput 的显隐切换与无障碍属性，复用同一套 .pw-field/.pw-toggle 样式。 -->
<script lang="ts">
let {
  value = $bindable(''),
  placeholder = '',
  autocomplete = '',
  invalid = false,
  describedby = undefined,
  onkeydown,
  onkeyup,
  oninput,
}: {
  value?: string;
  placeholder?: string;
  autocomplete?: string;
  invalid?: boolean;
  describedby?: string | undefined;
  onkeydown?: (e: KeyboardEvent) => void;
  onkeyup?: (e: KeyboardEvent) => void;
  oninput?: (v: string) => void;
} = $props();

let show = $state(false);
</script>

<div class="pw-field">
  <input
    class="input"
    type={show ? 'text' : 'password'}
    {placeholder}
    aria-label={placeholder}
    autocomplete={autocomplete}
    {value}
    aria-invalid={invalid || undefined}
    aria-describedby={describedby}
    onkeydown={onkeydown}
    onkeyup={onkeyup}
    oninput={(e) => {
      value = e.currentTarget.value;
      oninput?.(value);
    }}
  />
  <button
    type="button"
    class="pw-toggle"
    aria-label={show ? '隐藏密码' : '显示密码'}
    aria-pressed={show}
    onclick={() => (show = !show)}
  >
    {#if show}
      <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
        <path d="M17.94 17.94A10.07 10.07 0 0 1 12 20C5 20 1 12 1 12a18.5 18.5 0 0 1 5.06-5.94M9.9 4.24A9.12 9.12 0 0 1 12 4c7 0 11 8 11 8a18.5 18.5 0 0 1-2.16 3.19M1 1l22 22" />
        <path d="M9.5 9.5a3 3 0 0 0 4.24 4.24" />
      </svg>
    {:else}
      <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
        <path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z" />
        <circle cx="12" cy="12" r="3" />
      </svg>
    {/if}
  </button>
</div>
