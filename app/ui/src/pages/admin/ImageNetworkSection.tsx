// 镜像与网络配置（系统管理 → 运维 → 镜像与网络）：
// - 应用/面板镜像都发布在 GHCR（ghcr.io/sunnymoremore），国内 NAS 直连常超时；
//   应用镜像拉取由 Docker 守护进程执行（面板经 docker.sock 发起），面板无法对单次拉取挂代理，
//   正解是「换镜像源前缀」——用实测可用的国内公共加速域名替换 ghcr.io（免费免登录，
//   预设毫秒镜像 ghcr.1ms.run / SparkCR ghcr.sparkcr.cn，均为第三方公益服务，可用性可能变化）；
// - 应用镜像 tag 与面板版本独立（各自发版互不牵连），默认 latest，可显式指定；
// - 出网代理仅作用于面板自身的版本检查 / 源探测请求；拉取加速请用镜像源或 Docker 层代理。
import { useEffect, useState } from 'react';
import { api } from '../../client';

type Cfg = { imagePrefix: string; wechatTag: string; httpProxy: string };
type CheckResult = { image: string; status: 'ok' | 'missing' | 'unreachable'; ms: number; message: string };

const DEFAULT_PREFIX = 'ghcr.io/sunnymoremore';
const DEFAULT_NS = 'sunnymoremore';

export function ImageNetworkSection() {
  const [cfg, setCfg] = useState<Cfg>({ imagePrefix: '', wechatTag: '', httpProxy: '' });
  const [effective, setEffective] = useState('');
  const [envWechatImage, setEnvWechatImage] = useState(false);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [checking, setChecking] = useState(false);
  const [msg, setMsg] = useState('');
  const [check, setCheck] = useState<CheckResult | null>(null);

  useEffect(() => {
    api
      .imageConfigGet()
      .then((r) => {
        setCfg({ imagePrefix: r.imagePrefix, wechatTag: r.wechatTag, httpProxy: r.httpProxy });
        setEffective(r.effectiveWechatImage);
        setEnvWechatImage(r.envWechatImage);
      })
      .catch(() => setMsg('读取配置失败'))
      .finally(() => setLoading(false));
  }, []);

  const save = async () => {
    setBusy(true);
    setMsg('');
    try {
      const r = await api.imageConfigSet({
        imagePrefix: cfg.imagePrefix.trim(),
        wechatTag: cfg.wechatTag.trim(),
        httpProxy: cfg.httpProxy.trim(),
      });
      setEffective(r.effectiveWechatImage);
      setMsg('已保存，应用镜像源即刻生效（新建/升级应用按新源拉取；已运行容器不受影响）');
    } catch (e: any) {
      setMsg(`保存失败：${e?.message || e}`);
    } finally {
      setBusy(false);
    }
  };

  const runCheck = async () => {
    setChecking(true);
    setCheck(null);
    try {
      setCheck(await api.imageConfigCheck());
    } catch (e: any) {
      setMsg(`检测失败：${e?.message || e}`);
    } finally {
      setChecking(false);
    }
  };

  const field = (label: string, key: keyof Cfg, placeholder: string, desc: string, mono = true) => (
    <div style={{ marginBottom: 12 }}>
      <div className="muted small" style={{ marginBottom: 4 }}>
        <b>{label}</b> · {desc}
      </div>
      <input
        type="text"
        className="input"
        style={{ width: '100%', fontFamily: mono ? 'ui-monospace, monospace' : undefined, fontSize: 12 }}
        value={cfg[key]}
        placeholder={placeholder}
        onChange={(e) => setCfg({ ...cfg, [key]: e.target.value })}
      />
    </div>
  );

  return (
    <section className="panel-card" aria-label="镜像与网络">
      <div className="section-row">
        <span className="section-title">镜像与网络</span>
        <span className="muted small">应用镜像拉取走 Docker 直连镜像源；国内网络不稳时，把镜像源换成国内同步副本</span>
      </div>
      {loading ? (
        <div className="muted small">读取中…</div>
      ) : (
        <>
          <div className="muted small" style={{ marginBottom: 10 }}>
            当前生效的应用镜像引用：<span className="mono">{effective || '…'}</span>
          </div>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, marginBottom: 14 }}>
            <button
              type="button"
              className="btn"
              title="恢复官方 GHCR 源，清空自定义前缀"
              onClick={() => {
                setCfg({ ...cfg, imagePrefix: '' });
                setMsg('已切回官方源（ghcr.io），确认后点击保存');
              }}
            >
              官方 GHCR 源
            </button>
            <button
              type="button"
              className="btn"
              title="毫秒镜像公共加速（免费、免登录，ghcr.io 域名替换实测可用；第三方公益服务，可用性可能变化）"
              onClick={() => {
                setCfg({ ...cfg, imagePrefix: 'ghcr.1ms.run/' + (cfg.imagePrefix.split('/')[1] || DEFAULT_NS) });
                setMsg('已填入毫秒镜像加速源，确认后点击保存');
              }}
            >
              毫秒镜像（国内免费）
            </button>
            <button
              type="button"
              className="btn"
              title="SparkCR 公共加速（免费、免登录，实测秒级拉取；第三方公益服务，可用性可能变化）"
              onClick={() => {
                setCfg({ ...cfg, imagePrefix: 'ghcr.sparkcr.cn/' + (cfg.imagePrefix.split('/')[1] || DEFAULT_NS) });
                setMsg('已填入 SparkCR 加速源，确认后点击保存');
              }}
            >
              SparkCR（国内免费）
            </button>
            <button type="button" className="btn" disabled={checking} onClick={() => void runCheck()}>
              {checking ? '检测中…' : '检测可达性'}
            </button>
          </div>
          {field(
            '镜像源前缀',
            'imagePrefix',
            DEFAULT_PREFIX + '（留空 = 官方源）',
            'registry[/命名空间]，不要带 http(s)://；官方源留空即可',
          )}
          {field('应用镜像 tag', 'wechatTag', 'latest（默认）', '与面板版本独立：面板升级不牵动应用镜像，反之亦然；一般保持 latest。可填 snapshot tag（如 1.1.0-snapshot）手动升级预发布版本——检查更新按 digest 对比，不会主动报告 snapshot', true)}
          {field(
            '面板出网代理',
            'httpProxy',
            '如 http://192.168.1.1:7890（留空 = 不走代理）',
            '仅面板自身的版本检查/源探测使用；应用镜像拉取需在 Docker 层配代理',
            true,
          )}
          <div style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
            <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void save()}>
              {busy ? '保存中…' : '保存'}
            </button>
            {envWechatImage && <span className="muted small">部署模板设置了 ZW_WECHAT_IMAGE；此处前缀留空时按它兜底</span>}
            {msg && <span className="muted small">{msg}</span>}
          </div>
          {check && (
            <div className="muted small" style={{ marginTop: 8 }}>
              检测 <span className="mono">{check.image}</span>：
              {check.status === 'ok' ? (
                <span style={{ color: 'var(--wx-green-dark)' }}>✓ {check.message}</span>
              ) : check.status === 'missing' ? (
                <span style={{ color: 'var(--warn)' }}>△ {check.message}</span>
              ) : (
                <span style={{ color: 'var(--danger)' }}>✗ {check.message}</span>
              )}
            </div>
          )}
          <div className="muted small" style={{ marginTop: 10 }}>
            说明：面板升级 / 应用「一键升级」也会按此镜像源拉取；若整个源都不可达，可在 Docker 层配置代理（daemon.json 或 systemd
            环境变量）后重启 Docker。
          </div>
        </>
      )}
    </section>
  );
}

export default ImageNetworkSection;
