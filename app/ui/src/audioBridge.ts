// 应用桌面的音频桥：把 KasmVNC 之外的音频通道接进面板自己的控制条。
// 服务端推 44.1kHz 立体声 Int16（audio 事件），前端用 Web Audio 播放；麦克风走反向 micdata 事件。
// 面板没有内嵌 kclient 页面，本模块直连被代理的 /desktop/<id>/audio/socket.io，
// 由此获得「只有聚焦的应用出声」与手势恢复播放两个特性。
// 非安全上下文（局域网 HTTP）浏览器不给 getUserMedia，此时只启用扬声器。
// 播放/采集/脚本加载的实现分别在 ./audio/speaker.ts、./audio/mic.ts、./audio/ioLoader.ts。
import { loadSocketIo, type SocketLike } from './audio/ioLoader';
import { SpeakerStream } from './audio/speaker';
import { MicPipeline } from './audio/mic';

export class DesktopAudioBridge {
  private socket: SocketLike | null = null;
  private speaker: SpeakerStream | null = null;
  private mic: MicPipeline | null = null;
  private focused = false;
  private streamOpen = false;
  private micWanted = false;
  private resumeHandler: (() => void) | null = null;
  private disposed = false;

  constructor(
    private readonly id: string,
    micEnabled = false,
  ) {
    this.micWanted = micEnabled;
  }

  setMicEnabled(on: boolean): void {
    if (this.disposed) return;
    this.micWanted = on;
    if (on && this.focused) void this.mic?.start();
    else this.mic?.stop();
  }

  async connect(): Promise<void> {
    if (this.socket || this.disposed) return;
    const io = await loadSocketIo(this.id);
    if (this.disposed) return;

    const socket: SocketLike = io(window.location.origin, {
      path: `/remote/${this.id}/audio/socket.io`,
      transports: ['websocket', 'polling'],
      withCredentials: true,
      reconnection: true,
    });
    socket.on('audio', (data: ArrayBuffer) => {
      if (this.focused) this.speaker?.feed(data);
    });
    socket.on('connect', () => {
      if (this.focused) this.open();
    });
    // Must re-open after reconnecting, otherwise the server will not resume streaming (container recreation and network jitter both trigger it).
    socket.on('disconnect', () => {
      this.streamOpen = false;
      this.detachResumeHandler();
    });
    this.socket = socket;
    this.mic = new MicPipeline(socket, () => this.focused && !this.disposed);
  }

  setActive(on: boolean): void {
    if (this.disposed) return;
    this.focused = on;
    if (on) {
      this.open();
      void this.mic?.start();
    } else {
      this.close();
      this.mic?.stop();
    }
  }

  /** The desktop lives in an iframe and user gestures do not bubble to the parent window — the page resumes the playback context here. */
  resumePlayback(): void {
    if (!this.disposed) void this.speaker?.audioCtx?.resume().catch(() => undefined);
  }

  private open(): void {
    const socket = this.socket;
    if (!socket?.connected) return;
    if (!this.streamOpen) {
      socket.emit('open', '');
      this.streamOpen = true;
    }
    if (!this.speaker) {
      this.speaker = new SpeakerStream();
      this.speaker.init();
    }
    this.armResumeOnGesture();
  }

  private close(): void {
    if (this.socket && this.streamOpen) {
      try {
        this.socket.emit('close', '');
      } catch {
        /* link already broken */
      }
    }
    this.streamOpen = false;
    this.detachResumeHandler();
    this.speaker?.destroy();
    this.speaker = null;
  }

  private detachResumeHandler(): void {
    if (!this.resumeHandler) return;
    window.removeEventListener('pointerdown', this.resumeHandler, true);
    window.removeEventListener('keydown', this.resumeHandler, true);
    this.resumeHandler = null;
  }

  private armResumeOnGesture(): void {
    const ctx = this.speaker?.audioCtx;
    if (!ctx || ctx.state !== 'suspended' || this.resumeHandler) return;
    const handler = () => {
      void this.speaker?.audioCtx?.resume().catch(() => undefined);
      this.detachResumeHandler();
    };
    this.resumeHandler = handler;
    window.addEventListener('pointerdown', handler, true);
    window.addEventListener('keydown', handler, true);
  }

  destroy(): void {
    this.disposed = true;
    this.close();
    this.mic?.stop();
    try {
      this.socket?.disconnect();
    } catch {
      /* already cut off */
    }
    this.socket = null;
    this.mic = null;
  }
}
