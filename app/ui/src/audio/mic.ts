// 麦克风上行管线：采集 → 静音门限过滤 → Int16 编码 → socket 发送。
// 封装成独立管线类，桥接层只负责开关与焦点判定。
import type { SocketLike } from './ioLoader';

const MIC_FRAME = 512;
const MIC_FLOOR = 0.01;

function peakAmplitude(samples: Float32Array): number {
  let peak = 0;
  for (const value of samples) {
    const magnitude = Math.abs(value);
    if (magnitude > peak) peak = magnitude;
  }
  return peak;
}

export class MicPipeline {
  private stream: MediaStream | null = null;
  private ctx: AudioContext | null = null;
  private node: ScriptProcessorNode | null = null;
  private source: MediaStreamAudioSourceNode | null = null;

  constructor(
    private readonly socket: SocketLike,
    // 实时焦点判定：失焦瞬间到达的帧不再上传。
    private readonly isLive: () => boolean,
  ) {}

  get running(): boolean {
    return this.ctx !== null;
  }

  async start(): Promise<void> {
    if (this.ctx || !this.socket) return;
    const devices = navigator.mediaDevices;
    if (!window.isSecureContext || !devices?.getUserMedia) return;

    try {
      const stream = await devices.getUserMedia({ audio: true });
      if (!this.isLive()) {
        stream.getTracks().forEach((track) => {
          track.stop();
        });
        return;
      }
      this.stream = stream;
      const Ctor = (window as any).AudioContext || (window as any).webkitAudioContext;
      const ctx: AudioContext = new Ctor();
      this.ctx = ctx;
      this.source = ctx.createMediaStreamSource(stream);
      this.node = ctx.createScriptProcessor(MIC_FRAME, 1, 1);
      this.source.connect(this.node);
      this.node.connect(ctx.destination);
      this.node.onaudioprocess = (event) => {
        if (!this.isLive() || !this.socket) return;
        const input = event.inputBuffer.getChannelData(0);
        if (peakAmplitude(input) < MIC_FLOOR) return; // silent frames are not uploaded, saving bandwidth
        const pcm = Int16Array.from(input, (v) => Math.max(-32768, Math.min(32767, v * 32767)));
        this.socket.emit('micdata', pcm.buffer);
      };
    } catch {
      this.stop();
    }
  }

  stop(): void {
    try {
      if (this.node) this.node.onaudioprocess = null;
      this.node?.disconnect();
      this.source?.disconnect();
      this.stream?.getTracks().forEach((track) => {
        track.stop();
      });
      void this.ctx?.close();
    } catch {
      /* release failure does not affect the main flow */
    }
    this.node = null;
    this.source = null;
    this.stream = null;
    this.ctx = null;
  }
}
