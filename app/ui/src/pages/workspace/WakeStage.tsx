// 休眠 / 唤醒过渡界面：把「容器已停、正在原地启动」讲清楚，并传达免扫码的安心感。
import { IcBolt, IcCheck, IcAlert, IcRestart } from '../../glyphs';

function MoonIcon({ size = 34 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M20.5 14.2A8.5 8.5 0 0 1 9.8 3.5a8.5 8.5 0 1 0 10.7 10.7z" />
      <path d="M17 3.5v3M15.5 5h3" opacity=".75" />
    </svg>
  );
}

export function WakeStage({
  appName,
  waking,
  wakeErr,
  onRetry,
}: {
  appName?: string;
  waking: boolean;
  wakeErr: string;
  onRetry: () => void;
}) {
  const failed = !!wakeErr && !waking;
  return (
    <div className="wake-stage">
      <div className={'wake-card' + (waking ? ' is-waking' : '') + (failed ? ' is-error' : '')}>
        <div className="wake-emblem">
          <span className="wake-halo wake-halo-a" />
          <span className="wake-halo wake-halo-b" />
          <span className="wake-disc">
            {failed ? <IcAlert size={30} /> : waking ? <IcBolt size={30} /> : <MoonIcon size={32} />}
          </span>
        </div>

        <div className={'wake-pill' + (waking ? ' is-active' : '') + (failed ? ' is-error' : '')}>
          <span className="wake-pill-dot" />
          {failed ? '唤醒未完成' : waking ? '正在唤醒' : '已休眠 · 资源已释放'}
        </div>

        <div className="wake-title">
          {failed ? '唤醒遇到问题' : waking ? '正在唤醒应用…' : '应用已进入休眠'}
        </div>
        <div className="wake-desc">
          {failed
            ? wakeErr
            : waking
              ? `正在为「${appName || '该应用'}」原地启动桌面，稍候片刻，完成后会自动进入。`
              : `「${appName || '该应用'}」因长时间无人使用已自动休眠，内存与 CPU 已释放；再次打开会自动唤醒。`}
        </div>

        {waking && (
          <div className="wake-progress" role="progressbar" aria-label="唤醒进度">
            <span className="wake-progress-bar" />
          </div>
        )}

        {failed ? (
          <button type="button" className="btn btn-primary wake-btn" onClick={onRetry}>
            <IcRestart size={16} />
            重新唤醒
          </button>
        ) : (
          <div className="wake-assurances">
            <span className="wake-tag"><IcCheck size={13} /> 登录态已保留</span>
            <span className="wake-tag"><IcCheck size={13} /> 聊天记录与数据完整</span>
            <span className="wake-tag"><IcCheck size={13} /> 免扫码 · 自动恢复</span>
          </div>
        )}
      </div>
    </div>
  );
}
