// socket.io 客户端脚本加载器：由应用容器伺服、版本未知，无法打包本地副本，只能运行时注入 <script>。
// 每个应用加载一次；失败时必须移除 <script>，下次启用才能重试。
export interface SocketLike {
  connected: boolean;
  on(event: string, cb: (...args: any[]) => void): void;
  emit(event: string, ...args: any[]): void;
  disconnect(): void;
}

const pendingLoads = new Map<string, Promise<any>>();

export function loadSocketIo(id: string): Promise<any> {
  const global = window as any;
  if (global.io) return Promise.resolve(global.io);
  const cached = pendingLoads.get('socketio');
  if (cached) return cached;

  const script = document.createElement('script');
  script.id = 'zhiwei-socketio';
  script.src = `/remote/${encodeURIComponent(id)}/audio/socket.io/socket.io.js`;
  const loading = new Promise<any>((resolve, reject) => {
    script.onload = () => (global.io ? resolve(global.io) : reject(new Error('io 未就绪')));
    script.onerror = () => {
      script.remove();
      pendingLoads.delete('socketio');
      reject(new Error('加载 socket.io 失败'));
    };
  });
  pendingLoads.set('socketio', loading);
  document.head.appendChild(script);
  return loading;
}
