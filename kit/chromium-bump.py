#!/usr/bin/env python3
"""把应用镜像里锚定的 Chromium 升级到 Debian bookworm 的最新构建（或指定版本）。

Chromium 不能跟随滚动更新：新版本在本容器栈上崩过不止一次，因此 guest/Dockerfile
从 snapshot.debian.org 的固定快照安装。脚本只处理机械部分：
  1. 查版本：bookworm（~deb12uN）最新，或命令行指定；
  2. 查快照：chromium 与 chromium-common 在 amd64/arm64 都存在的最后快照；
  3. 核对：拉该快照双架构的 Packages 索引，确认版本匹配；
  4. 回写 guest/Dockerfile 的两行 ARG。

写完后仍须构建应用镜像并跑全部探针，实际打开 Chromium 应用、
重启一次看画面，才允许合并——脚本不替代这套人工验证。

网络韧性（snapshot.debian.org 偶发 502/超时/限流）：
  - 重试为**抖动指数退避**（2/4/8s 基础上叠加随机抖动，避免多任务同步重试踩踏）；
  - 4xx（除 429）不重试，直接报错——重试参数错误只会浪费时间；
  - **本地缓存 + If-Modified-Since/ETag**：archive 快照路径不可变（永久缓存），
    mr 目录类接口按 TTL 缓存并优先用 Last-Modified/ETag 条件请求，未变更直接复用，
    减少对镜像站的压力。缓存目录可用 ZW_BUMP_CACHE 覆盖。

输出模式：
  - 默认：人读文本（保持旧行为兼容）；
  - --json：结构化结果（CI 门禁/面板-e2e 直接消费，不再解析 stdout 文本）；
  - --dry-run：完整算出目标快照与校验结果，但**不写文件**。

用法：
  ./kit/chromium-bump.py                         # 升到最新
  ./kit/chromium-bump.py 154.0.8037.57-1~deb12u1 # 指定版本
  ./kit/chromium-bump.py --check                 # 只报告差距，不改文件（落后退码 1）
  ./kit/chromium-bump.py --dry-run --json        # 机读输出，不改文件
  ./kit/chromium-bump.py --no-cache              # 忽略本地缓存强制联网
  ./kit/chromium-bump.py --selftest              # 离线自测（不联网、不改真实 Dockerfile）
"""
import argparse
import hashlib
import json
import lzma
import os
import random
import re
import tempfile
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DOCKERFILE = ROOT / 'guest' / 'Dockerfile'
API = 'https://snapshot.debian.org/mr'
ARCHIVE = 'https://snapshot.debian.org/archive/debian-security'
# Dockerfile 装 chromium，它硬依赖同版本的 chromium-common；应用镜像是双架构。
NEEDED_PACKAGES = ('chromium', 'chromium-common')
TARGET_ARCHES = ('amd64', 'arm64')
BOOKWORM_RE = re.compile(r'^(\d+(?:\.\d+)+)-(\d+)~deb12u(\d+)$')
FETCH_TIMEOUT = 120
FETCH_ATTEMPTS = 4  # 5xx/超时/限流的重试上限；4xx 不在此列
BACKOFF_BASE = 2.0  # 指数退避底数：2s→4s→8s，另加 ±25% 抖动防同步重试踩踏
MR_TTL = 3 * 3600  # mr 目录缓存 3 小时（新构建到达频率远低于此）
CACHE_DIR = Path(os.environ.get('ZW_BUMP_CACHE') or Path.home() / '.cache' / 'zhiwei' / 'chromium-bump')
NO_CACHE = False  # --no-cache 置 True


def _cache_files(url: str) -> tuple[Path, Path]:
    key = hashlib.sha1(url.encode('utf-8')).hexdigest()
    return CACHE_DIR / f'{key}.body', CACHE_DIR / f'{key}.meta'


def open_url(req: urllib.request.Request):
    """HTTP 出口单点（selftest 里可注入假响应，离线验证缓存/条件请求逻辑）。"""
    return urllib.request.urlopen(req, timeout=FETCH_TIMEOUT)


def _retry_sleep(attempt: int) -> None:
    # 指数退避 + ±25% 全抖动：多进程/多次运行不会在相同时刻齐刷刷重试把站点踩死。
    base = BACKOFF_BASE * (2 ** (attempt - 1))
    time.sleep(max(0.0, base * (1 + random.uniform(-0.25, 0.25))))


def fetch(url: str, *, ttl: float | None = None, soft_404: bool = False) -> bytes | None:
    """GET，带抖动指数退避重试与条件请求缓存（urllib 对 304 抛 HTTPError，按异常处理）。

    ttl=None 表示内容不可变（archive 快照路径）→ 命中即复用、不发起请求；
    ttl=N 表示 N 秒内视为新鲜；过期则带 If-Modified-Since/If-None-Match 再验证，
    服务端 304 直接复用缓存体。仅对 snapshot.debian.org 的 URL 生效。
    网络失败但缓存存在且不太旧（4×TTL 内）→ 降级复用（stale-on-error）。
    soft_404=True 时 404 返回 None（版本回退探测用），否则 4xx 直接报错。
    """
    from urllib.parse import urlparse

    cacheable = (not NO_CACHE) and urlparse(url).netloc.endswith('snapshot.debian.org')
    body_f, meta_f = (_cache_files(url) if cacheable else (None, None))
    now = time.time()
    meta = _load_meta(meta_f)

    if cacheable and body_f.exists():
        if ttl is None or now - meta.get('saved_at', 0) < (ttl or 0):
            return body_f.read_bytes()  # 新鲜/不可变：零网络
        cond = {}
        if meta.get('etag'):
            cond['If-None-Match'] = meta['etag']
        elif meta.get('last_modified'):
            cond['If-Modified-Since'] = meta['last_modified']
    else:
        cond = {}

    last: Exception | None = None
    for attempt in range(1, FETCH_ATTEMPTS + 1):
        try:
            req = urllib.request.Request(url, headers={'User-Agent': 'zhiwei-chromium-bump', **cond})
            with open_url(req) as resp:
                data = resp.read()
                if cacheable:
                    _store_cache(body_f, meta_f, data, resp, now)
                return data
        except urllib.error.HTTPError as e:
            if e.code == 304 and cacheable and body_f.exists():
                return body_f.read_bytes()
            if soft_404 and e.code == 404:
                return None
            if 400 <= e.code < 500 and e.code != 429:
                raise SystemExit(f'✗ 取 {url} 失败（HTTP {e.code}，参数/路径错误不重试）：{e.reason}') from e
            last = e  # 5xx/429 落入退避重试
        except Exception as e:
            last = e
        if attempt < FETCH_ATTEMPTS:
            _retry_sleep(attempt)

    if cacheable and body_f.exists() and now - meta.get('saved_at', now) < 4 * (ttl or 3600):
        return body_f.read_bytes()  # stale-on-error：站点限流时宁可给旧数据（仅影响"最新"判断，不损坏正确性）
    raise SystemExit(
        f'✗ 取 {url} 失败（重试 {FETCH_ATTEMPTS} 次，snapshot.debian.org 可能限流；稍后再跑，或用 ZW_BUMP_CACHE/缓存预热）：{last}'
    )


def _load_meta(meta_f: Path | None) -> dict:
    if meta_f is None or not meta_f.exists():
        return {}
    try:
        return json.loads(meta_f.read_text(encoding='utf-8'))
    except (OSError, ValueError):
        return {}


def _store_cache(body_f: Path, meta_f: Path, data: bytes, resp, saved_at: float) -> None:
    """写缓存体与元数据（Last-Modified/ETag 供后续条件请求）。缓存只是加速，写失败不影响本次结果。"""
    try:
        CACHE_DIR.mkdir(parents=True, exist_ok=True)
        body_f.write_bytes(data)
        headers = getattr(resp, 'headers', None) or {}

        def h(name: str) -> str:
            try:
                return headers.get(name) or ''
            except Exception:
                return ''

        meta_f.write_text(
            json.dumps({'saved_at': saved_at, 'last_modified': h('Last-Modified'), 'etag': h('ETag')}),
            encoding='utf-8',
        )
    except OSError:
        pass


def fetch_json(url: str, *, ttl: float | None = MR_TTL, soft_404: bool = False):
    data = fetch(url, ttl=ttl, soft_404=soft_404)
    return None if data is None else json.loads(data)


def version_sort_key(version: str):
    match = BOOKWORM_RE.match(version)
    return tuple(int(part) for part in match.group(1).split('.')), int(match.group(2)), int(match.group(3))


def candidate_versions(mr_result: list[dict]) -> list[str]:
    """纯函数：从 snapshot mr /package/chromium/ 的 result 列表挑 bookworm 构建。"""
    return [r['version'] for r in mr_result if BOOKWORM_RE.match(r.get('version', ''))]


def pick_latest(candidates: list[str]) -> str:
    if not candidates:
        # 空候选时直接 max() 会抛 "max() arg is an empty sequence"，定位困难；给明确原因。
        raise SystemExit('✗ snapshot.debian.org 上没有任何 bookworm(~deb12uN) 的 chromium 构建记录，无法确定最新版')
    return max(candidates, key=version_sort_key)


def newest_bookworm() -> str:
    return pick_latest(candidate_versions(fetch_json(f'{API}/package/chromium/')['result']))


def arch_first_seen(data: dict, arch: str) -> list[str]:
    """纯函数：从 binfiles?fileinfo=1 的返回里抽该架构在 debian-security 的 first_seen 列表。"""
    seen: list[str] = []
    for entry in data['result']:
        if entry['architecture'] != arch:
            continue
        seen += [info['first_seen'] for info in data['fileinfo'].get(entry['hash'], []) if info['archive_name'] == 'debian-security']
    return seen


def first_seen_stamp(package: str, version: str, arch: str, *, soft: bool = False) -> str | None:
    """该包该版本在 debian-security 指定架构的最早快照戳；soft=True 时缺记录返回 None 而非报错。"""
    quoted = urllib.request.quote(version)
    data = fetch_json(f'{API}/binary/{package}/{quoted}/binfiles?fileinfo=1', ttl=MR_TTL, soft_404=soft)
    if data is None:
        if soft:
            return None
        raise SystemExit(f'✗ {package} {version} 在 debian-security 里没有 {arch} 构建')
    seen = arch_first_seen(data, arch)
    if not seen:
        if soft:
            return None
        raise SystemExit(f'✗ {package} {version} 在 debian-security 里没有 {arch} 构建')
    return min(seen)


def choose_snapshot(version: str, *, soft: bool = False) -> str | None:
    # 4 次（2 包 × 2 架构）first_seen 查询彼此独立、纯网络 I/O：并发把串行 4 个往返压成一波；
    # snapshot.debian.org 偶发 502/超时，并发+缓存也降低总时延方差。结果取 max = 四者都齐的最早快照。
    pairs = [(pkg, arch) for pkg in NEEDED_PACKAGES for arch in TARGET_ARCHES]
    with ThreadPoolExecutor(max_workers=len(pairs)) as pool:
        stamps = list(pool.map(lambda p: first_seen_stamp(p[0], version, p[1], soft=soft), pairs))
    if soft and any(s is None for s in stamps):
        return None
    return max(stamps)  # type: ignore[type-var]


def snapshot_is_complete(snapshot: str, version: str) -> bool:
    """轻量版核对（不打印、缺包不抛错），供 resolve_best 逐个试版本时用。"""
    def check(arch: str) -> bool:
        url = f'{ARCHIVE}/{snapshot}/dists/bookworm-security/main/binary-{arch}/Packages.xz'
        data = fetch(url, ttl=None, soft_404=True)
        if data is None:
            return False
        present = parse_packages_index(lzma.decompress(data).decode('utf-8', 'replace'))
        return all((pkg, version) in present for pkg in NEEDED_PACKAGES)

    with ThreadPoolExecutor(max_workers=len(TARGET_ARCHES)) as pool:
        return all(pool.map(check, TARGET_ARCHES))


def resolve_best(max_tries: int = 5) -> tuple[str, str]:
    """从最新往回找第一个"双架构快照齐全且索引含全部所需包"的版本（真实数据里最新版
    偶有已发布但快照/索引未齐的情况，逐个回退比直接失败可用得多）。返回 (version, snapshot)。"""
    cands = sorted(candidate_versions(fetch_json(f'{API}/package/chromium/')['result']), key=version_sort_key, reverse=True)
    tried: list[str] = []
    for v in cands[:max_tries]:
        tried.append(v)
        snap = choose_snapshot(v, soft=True)
        if snap and snapshot_is_complete(snap, v):
            return v, snap
    raise SystemExit(f'✗ 最近 {len(tried)} 个 bookworm 构建（{", ".join(tried)}）都没有双架构齐全的可锚定快照，稍后重试或人工指定版本')


def parse_packages_index(text: str) -> set[tuple[str, str]]:
    """纯函数：Packages 索引文本 → {(Package, Version)}。"""
    return {(m.group(1), m.group(2)) for m in re.finditer(r'^Package: (\S+)\n(?:.+\n)*?Version: (\S+)', text, re.M)}


def assert_snapshot_complete(snapshot: str, version: str, *, quiet: bool = False) -> list[str]:
    """双架构 Packages.xz 校验（并发下载+解压）；任一架构缺包即整体失败。返回缺包描述列表（空=通过）。"""
    def check(arch: str) -> tuple[str, list[str]]:
        # archive 快照路径内容不可变 → 永久缓存（ttl=None），重复巡检不再重复拉大包。
        url = f'{ARCHIVE}/{snapshot}/dists/bookworm-security/main/binary-{arch}/Packages.xz'
        index = lzma.decompress(fetch(url, ttl=None)).decode('utf-8', 'replace')
        present = parse_packages_index(index)
        return arch, [pkg for pkg in NEEDED_PACKAGES if (pkg, version) not in present]

    with ThreadPoolExecutor(max_workers=len(TARGET_ARCHES)) as pool:
        results = list(pool.map(check, TARGET_ARCHES))
    missing: list[str] = []
    for arch, absent in results:
        if absent:
            missing.append(f'{arch}: {", ".join(absent)}')
        elif not quiet:
            print(f'  ✓ {arch}：{", ".join(NEEDED_PACKAGES)} {version} 都在快照 {snapshot} 里')
    if missing:
        raise SystemExit(f'✗ 快照 {snapshot} 缺包——{ "；".join(missing) }（版本 {version}）')
    return missing


def anchored() -> tuple[str, str]:
    text = DOCKERFILE.read_text(encoding='utf-8')
    snap = re.search(r'^ARG CHROMIUM_SNAPSHOT=(\S+)$', text, re.M).group(1)
    version = re.search(r'^ARG CHROMIUM_VERSION=(\S+)$', text, re.M).group(1)
    return snap, version


def write_anchor(snapshot: str, version: str) -> None:
    text = DOCKERFILE.read_text(encoding='utf-8')
    text = re.sub(r'^ARG CHROMIUM_SNAPSHOT=\S+$', f'ARG CHROMIUM_SNAPSHOT={snapshot}', text, flags=re.M)
    text = re.sub(r'^ARG CHROMIUM_VERSION=\S+$', f'ARG CHROMIUM_VERSION={version}', text, flags=re.M)
    DOCKERFILE.write_text(text, encoding='utf-8')


def run_bump(version_arg: str | None, check: bool, dry_run: bool, as_json: bool) -> int:
    """主流程，返回进程退出码。--json 时结构化输出（供 CI 门禁消费），否则保持旧文本行为。"""
    old_snapshot, old_version = anchored()
    latest = newest_bookworm()
    result = {
        'anchored': {'snapshot': old_snapshot, 'version': old_version},
        'latest': latest,
        'target': None,
        'snapshot': None,
        'behind': bool(BOOKWORM_RE.match(old_version)) and version_sort_key(latest) > version_sort_key(old_version),
        'written': False,
        'dryRun': dry_run,
    }

    if check:
        # 供 CI/定期巡检使用：落后最新版则以非零码退出，让门禁能据此提醒升级（不改文件）。
        if not BOOKWORM_RE.match(old_version):
            note = f'⚠ 当前锚定 {old_version} 非标准 bookworm 版本，跳过比较'
            print(json.dumps({**result, 'message': note}, ensure_ascii=False) if as_json else note)
            return 0
        if result['behind']:
            msg = f'落后：当前 {old_version}，bookworm 最新 {latest}，建议运行本脚本升级'
            if as_json:
                print(json.dumps({**result, 'message': msg}, ensure_ascii=False))
            else:
                print(f'当前锚定：{old_version}（快照 {old_snapshot}）')
                print(f'bookworm 最新：{latest}')
                print(msg)
            return 1
        if as_json:
            print(json.dumps({**result, 'message': '已是 bookworm 最新版'}, ensure_ascii=False))
        else:
            print(f'当前锚定：{old_version}（快照 {old_snapshot}）')
            print(f'bookworm 最新：{latest}')
            print('已是 bookworm 最新版')
        return 0

    version = version_arg or None
    fallback = False
    if version is None:
        # 默认路径：最新版快照未必齐（实测有已发布但 binfiles 缺失的情况），逐个回退。
        version, snapshot = resolve_best()
        fallback = version != latest
    else:
        if not BOOKWORM_RE.match(version):
            raise SystemExit(f'✗ {version} 不是 bookworm 的构建（应形如 154.0.8037.57-1~deb12u1）')
        snapshot = choose_snapshot(version)
    result['target'] = version
    result['snapshot'] = snapshot
    result['resolvedFallback'] = fallback
    if version == old_version and not fallback:
        msg = '已是该版本，无需改动'
        print(json.dumps({**result, 'message': msg}, ensure_ascii=False) if as_json else msg)
        return 0
    if version_arg is None:
        pass  # resolve_best 已核对索引完整性
    else:
        assert_snapshot_complete(snapshot, version, quiet=as_json)
    if not dry_run:
        write_anchor(snapshot, version)
        result['written'] = True

    if as_json:
        print(json.dumps(result, ensure_ascii=False))
    else:
        extra = f'（最新版 {latest} 快照不全，已回退）' if fallback else ''
        print(f'当前锚定：{old_version}（快照 {old_snapshot}）')
        print(f'目标：{version}（快照 {snapshot}）{extra}' + ('【dry-run，未写文件】' if dry_run else ''))
        if not dry_run:
            print(f'已改 guest/Dockerfile：{old_version} → {version}（快照 {old_snapshot} → {snapshot}）')
            print('下一步：构建应用镜像并跑完 kit/gate 全部探针，再实际打开 Chromium 应用、重启一次看画面。')
    return 0


class _FakeResp:
    """selftest 用的假 HTTP 响应（read()+headers 元数据；304 以 HTTPError 抛出，与 urllib 一致）。"""

    def __init__(self, body: bytes, headers: dict | None = None):
        self._b = body
        self.headers = headers or {}

    def read(self) -> bytes:
        return self._b

    def __enter__(self):
        return self

    def __exit__(self, *a):
        return False


def _raise_304(url: str):
    raise urllib.error.HTTPError(url, 304, 'Not Modified', {}, None)


def selftest() -> None:
    """离线自测：版本解析/排序/过滤/回写 + 缓存与条件请求逻辑，全部不联网。"""
    # --- 版本解析：合法 bookworm 构建 → (主版本元组, 上游序号, deb 修订)
    key = version_sort_key('154.0.8037.57-1~deb12u1')
    assert key == ((154, 0, 8037, 57), 1, 1), key
    assert version_sort_key('154.0.8037.58-1~deb12u1') > version_sort_key('154.0.8037.57-1~deb12u1')
    assert version_sort_key('155.0.0.0-1~deb12u1') > version_sort_key('154.9.9.9-9~deb12u9')
    assert not BOOKWORM_RE.match('120.0.6099.109-0ubuntu0.22.04.1')
    assert not BOOKWORM_RE.match('154.0.8037.57-1deb12u1')  # 缺 ~

    # --- 纯函数：mr result 过滤 + 空候选报错
    cands = candidate_versions([{'version': '154.0.8037.57-1~deb12u1'}, {'version': '120-0ubuntu1'}, {'version': '155.0.1.2-1~deb12u3'}])
    assert cands == ['154.0.8037.57-1~deb12u1', '155.0.1.2-1~deb12u3'], cands
    assert pick_latest(cands) == '155.0.1.2-1~deb12u3'
    try:
        pick_latest([])
        raise AssertionError('空候选应 SystemExit')
    except SystemExit:
        pass

    # --- 纯函数：binfiles first_seen 架构过滤 + Packages 索引解析
    data = {
        'result': [
            {'architecture': 'amd64', 'hash': 'h1'},
            {'architecture': 'arm64', 'hash': 'h2'},
        ],
        'fileinfo': {
            'h1': [{'first_seen': '20260925T171425Z', 'archive_name': 'debian-security'}],
            'h2': [{'first_seen': '20260926T000000Z', 'archive_name': 'debian-security'}],
        },
    }
    assert arch_first_seen(data, 'amd64') == ['20260925T171425Z']
    assert arch_first_seen(data, 'i386') == []
    idx = parse_packages_index('Package: chromium\nVersion: 154.0.8037.57-1~deb12u1\n\nPackage: chromium-common\nVersion: 154.0.8037.57-1~deb12u1\n\nPackage: other\nVersion: 1.0\n')
    assert ('chromium', '154.0.8037.57-1~deb12u1') in idx and ('chromium-common', '154.0.8037.57-1~deb12u1') in idx

    # --- 版本回退：最新版 binfiles 缺失（soft_404→None）时自动取次新且索引齐全的构建
    with tempfile.TemporaryDirectory() as d2:
        globals()['CACHE_DIR'] = Path(d2) / 'cache'
        real_fetch = globals()['fetch']

        def fake_fetch(url, *, ttl=None, soft_404=False):
            if '/package/chromium/' in url:
                return json.dumps({'result': [{'version': '156.0.1.1-1~deb12u2'}, {'version': '155.0.2.2-1~deb12u1'}]}).encode()
            if '/binary/chromium/156' in url or '/binary/chromium-common/156' in url:
                return None if soft_404 else b'{}'
            if url.endswith('Packages.xz'):
                import lzma as _lz

                return _lz.compress(b'Package: chromium\nVersion: 155.0.2.2-1~deb12u1\n\nPackage: chromium-common\nVersion: 155.0.2.2-1~deb12u1\n')
            return json.dumps({
                'result': [{'architecture': a, 'hash': 'h' + a} for a in ('amd64', 'arm64')],
                'fileinfo': {
                    'hamd64': [{'first_seen': '20261001T000000Z', 'archive_name': 'debian-security'}],
                    'harm64': [{'first_seen': '20261001T000000Z', 'archive_name': 'debian-security'}],
                },
            }).encode()

        globals()['fetch'] = fake_fetch
        try:
            v, snap = resolve_best()
            assert v == '155.0.2.2-1~deb12u1' and snap == '20261001T000000Z', (v, snap)
        finally:
            globals()['fetch'] = real_fetch

    # --- 回写锚点：临时 Dockerfile 上验证两行 ARG 被正确替换且幂等

    with tempfile.TemporaryDirectory() as d:
        path = Path(d) / 'Dockerfile'
        sample = '# c\nARG CHROMIUM_SNAPSHOT=old\nFROM x\nARG CHROMIUM_VERSION=1.0-1~deb12u1\n'
        path.write_text(sample, encoding='utf-8')
        globals()['DOCKERFILE'] = path
        write_anchor('20260925T171425Z', '154.0.8037.57-1~deb12u1')
        got = path.read_text(encoding='utf-8')
        assert 'ARG CHROMIUM_SNAPSHOT=20260925T171425Z' in got, got
        assert 'ARG CHROMIUM_VERSION=154.0.8037.57-1~deb12u1' in got, got
        assert 'ARG CHROMIUM_SNAPSHOT=old' not in got, got
        assert anchored() == ('20260925T171425Z', '154.0.8037.57-1~deb12u1')

        # --- 缓存与条件请求：200 写入 → TTL 内命中零网络 → 过期带 IMS → 304 复用
        globals()['CACHE_DIR'] = Path(d) / 'cache'
        globals()['NO_CACHE'] = False
        calls: list[str] = []
        real_open = globals()['open_url']

        def fake_open(req):
            calls.append(req.full_url)
            # urllib.Request 会把头 key 规范化为首字母大写（If-modified-since），大小写无关匹配
            names = {k.lower() for k in req.headers}
            if 'if-modified-since' in names or 'if-none-match' in names:
                _raise_304(req.full_url)
            return _FakeResp(b'{"result":[]}', headers={'Last-Modified': 'Wed, 01 Oct 2025 00:00:00 GMT'})

        globals()['open_url'] = fake_open
        try:
            url = 'https://snapshot.debian.org/mr/package/chromium/'
            first = fetch(url, ttl=3600)
            assert first == b'{"result":[]}' and len(calls) == 1, calls
            second = fetch(url, ttl=3600)  # TTL 内：不再发起网络请求
            assert second == first and len(calls) == 1, calls
            globals()['CACHE_DIR'].joinpath(f'{hashlib.sha1(url.encode()).hexdigest()}.meta').write_text(
                json.dumps({'saved_at': time.time() - 7200, 'last_modified': 'Wed, 01 Oct 2025 00:00:00 GMT'}), encoding='utf-8'
            )
            third = fetch(url, ttl=3600)  # 过期 → 条件请求 → 304 复用旧体
            assert third == first and len(calls) == 2, calls
            # 不可变缓存（ttl=None）：直接命中，绝不联网
            calls.clear()
            assert fetch(url, ttl=None) == first and not calls
            # 4xx 不重试：400 立即 SystemExit
            globals()['open_url'] = lambda _r: (_ for _ in ()).throw(
                urllib.error.HTTPError(url, 404, 'Not Found', {}, None)
            )
            try:
                fetch('https://snapshot.debian.org/mr/definitely-missing', ttl=60)
                raise AssertionError('4xx 应 SystemExit')
            except SystemExit as se:
                assert '404' in str(se)
        finally:
            globals()['open_url'] = real_open

    print('✓ selftest 全部通过（离线：版本解析/过滤/回写 + 抖动退避缓存/条件请求/304/4xx 不重试）')


def main() -> None:
    parser = argparse.ArgumentParser(description='更新应用镜像锚定的 Chromium 版本')
    parser.add_argument('version', nargs='?', help='指定 bookworm 构建版本，省略则取最新')
    parser.add_argument('--check', action='store_true', help='只报告当前版本与最新版的差距（落后退码 1）')
    parser.add_argument('--dry-run', action='store_true', help='完整计算与校验，但不写文件')
    parser.add_argument('--json', action='store_true', help='结构化 JSON 输出（CI 门禁消费）')
    parser.add_argument('--no-cache', action='store_true', help='忽略本地缓存，强制联网')
    parser.add_argument('--selftest', action='store_true', help='离线自测（不联网、不改真实 Dockerfile）')
    args = parser.parse_args()

    if args.selftest:
        selftest()
        return
    if args.no_cache:
        globals()['NO_CACHE'] = True

    raise SystemExit(run_bump(args.version, args.check, args.dry_run, args.json))


if __name__ == '__main__':
    main()
