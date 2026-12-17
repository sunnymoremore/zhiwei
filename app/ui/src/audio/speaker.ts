// PCM 播放队列：接收 Int16 帧，拆左右声道后按时间线调度播放。
// 服务端推送 44.1kHz 立体声 Int16（audio 事件）；静默超时主动清空，防止延迟累积。
export const SR = 44_100;
export const CH = 2;
const GAP_MS = 100; // if no new packet arrives within this gap, drop the remaining buffer to prevent lag buildup

// 把交织的 Int16 帧拆成左右声道 Float32。
function deinterleave(joined: Float32Array, frames: number, audioBuffer: AudioBuffer): void {
  const left = audioBuffer.getChannelData(0);
  const right = audioBuffer.getChannelData(1);
  for (let i = 0, src = 0; i < frames; i++, src += CH) {
    left[i] = joined[src];
    right[i] = joined[src + 1];
  }
}

export class SpeakerStream {
  audioCtx: AudioContext | null = null;
  private gain: GainNode | null = null;
  private cursor = 0;
  private pending = new Float32Array(0);
  private emitting = false;
  private fresh = false;
  private idleTimer: number | undefined;

  init(): void {
    const Ctor = (window as any).AudioContext || (window as any).webkitAudioContext;
    const ctx: AudioContext = new Ctor({ sampleRate: SR });
    this.audioCtx = ctx;
    void ctx.resume().catch(() => undefined);
    const gain = ctx.createGain();
    gain.gain.value = 1;
    gain.connect(ctx.destination);
    this.gain = gain;
    this.cursor = ctx.currentTime;
    this.idleTimer = window.setInterval(() => {
      if (!this.emitting) return;
      if (this.fresh) this.fresh = false;
      else {
        this.pending = new Float32Array(0);
        this.emitting = false;
      }
    }, GAP_MS);
  }

  feed(data: ArrayBuffer): void {
    if (!this.audioCtx) return;
    this.fresh = true;
    const sample = Float32Array.from(new Int16Array(data), (v) => v / 32767);
    const joined = new Float32Array(this.pending.length + sample.length);
    joined.set(this.pending);
    joined.set(sample, this.pending.length);
    this.pending = joined;

    const frames = joined.length / CH;
    const seconds = frames / SR / CH; // aligns with the per-push frame duration on the container side
    if (seconds <= 0.05 && !this.emitting) return;
    this.emitting = true;

    const audioBuffer = this.audioCtx.createBuffer(CH, frames, SR);
    deinterleave(joined, frames, audioBuffer);
    this.pending = new Float32Array(0);
    this.cursor = Math.max(this.cursor, this.audioCtx.currentTime);
    const source = this.audioCtx.createBufferSource();
    source.buffer = audioBuffer;
    source.connect(this.gain!);
    source.start(this.cursor);
    this.cursor += audioBuffer.duration / CH;
  }

  destroy(): void {
    if (this.idleTimer !== undefined) window.clearInterval(this.idleTimer);
    this.idleTimer = undefined;
    this.pending = new Float32Array(0);
    this.emitting = false;
    try {
      void this.audioCtx?.close();
    } catch {
      /* already closed */
    }
    this.audioCtx = null;
    this.gain = null;
  }
}
