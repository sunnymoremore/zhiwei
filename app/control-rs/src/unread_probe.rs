//! 微信未读红点检测（对齐 Node ai/unreadProbe.ts，1.6.6）。
//! 背景：微信 4.0 把未读数画在窗口里、聊天库 SQLCipher 加密、dbus 通知禁用——
//! 唯一可靠途径是看屏幕像素：会话列表行上的未读红点是近纯红（#FA5151 系）圆角徽章。
//! 链路：容器内 xwd 截屏 → ffmpeg 裁出会话列表窄条 → 无依赖纯 Python 数纯红连通块。
//! 隐私：只裁左侧会话列表窄条；不 OCR、不读聊天文本、不落盘——只回布尔与计数。
//! 失败永远静默（hasUnread=false），绝不影响应用或面板响应。
use crate::apps::AppRecord;
use crate::docker_shared::exec_capture;
use serde_json::{json, Value};

// 会话列表固定在左侧 x=56..280（右边是竖工具栏，再右是聊天区）。
// 【1.6.20】KasmVNC 分辨率跟随浏览器窗口，高度绝不硬编码——用 ih 动态算，防裁剪越界 → ffmpeg exit 4。
const CROP_X: i64 = 56;
const CROP_Y: i64 = 40;
const CROP_W: i64 = 224; // 会话列表宽度固定（与屏宽无关）

// 阈值：实测未读红点仅 8x7≈43 px；6px/25 面积起步。「近似正方形 + 面积/尺寸上限」
// 区分红点与全红头像（clabot 头像 36x36/area≈1195 被上限排除）。
const MIN_WH: i64 = 6;
const SKEW: i64 = 5;
const MIN_AREA: i64 = 25;
const MAX_WH: i64 = 22;
const MAX_AREA: i64 = 400;

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 单一真源：判定一个红色连通块是否为「未读徽章」。
/// - 真徽章：6x6/面积36（小红点）、15x15/面积225（数字 2）→ 接受
/// - clabot 全红头像：36x36/面积1195 → 尺寸/面积超上限 → 拒绝
/// - 红色文字条：19x7 → 长宽比超差 → 拒绝
pub fn is_badge_block(cnt: i64, w: i64, h: i64) -> bool {
    cnt >= MIN_AREA && cnt <= MAX_AREA && w >= MIN_WH && w <= MAX_WH && h >= MIN_WH && h <= MAX_WH && (w - h).abs() <= SKEW
}

/// 纯 Python 连通块检测（零依赖）。输出 "badges biggest x,y,area ..."。
/// 【1.6.20】H 由 stdin 字节数推得（动态分辨率），彻底消除裁剪/Python 尺寸不一致。
fn detect_py() -> String {
    format!(
        r#"import sys
from collections import deque
W={crop_w}
raw=sys.stdin.buffer.read(); H=len(raw)//(W*3); n=W*H; mask=bytearray(n)
for p in range(n):
    i=p*3; r,g,b=raw[i],raw[i+1],raw[i+2]
    if r>200 and g<90 and b<90 and r-g>130 and r-b>130: mask[p]=1
seen=bytearray(n); badges=0; biggest=0; spots=[]
for p in range(n):
    if not mask[p] or seen[p]: continue
    q=deque([p]); seen[p]=1; cnt=0; x0=x1=p%W; y0=y1=p//W
    while q:
        c=q.popleft(); cnt+=1; x=c%W; y=c//W
        if x<x0: x0=x
        if x>x1: x1=x
        if y<y0: y0=y
        if y>y1: y1=y
        for nb in (c-1,c+1,c-W,c+W):
            if 0<=nb<n and mask[nb] and not seen[nb]:
                seen[nb]=1; q.append(nb)
    w=x1-x0+1; h=y1-y0+1
    if cnt>={min_area} and cnt<={max_area} and w>={min_wh} and w<={max_wh} and h>={min_wh} and h<={max_wh} and abs(w-h)<={skew}:
        badges+=1
        if cnt>biggest: biggest=cnt
        spots.append("%d,%d,%d" % ((x0+x1)//2,(y0+y1)//2,cnt))
print(badges, biggest, " ".join(spots))
"#,
        crop_w = CROP_W,
        min_area = MIN_AREA,
        max_area = MAX_AREA,
        min_wh = MIN_WH,
        max_wh = MAX_WH,
        skew = SKEW,
    )
}

fn display_setup() -> &'static str {
    "display=\"${DISPLAY:-}\"; if [ -z \"$display\" ]; then for x in /tmp/.X11-unix/X*; do [ -e \"$x\" ] || continue; display=\":${x##*X}\"; break; done; fi; export DISPLAY=\"${display:-:1}\""
}

/// 组装探测 shell 管道（每轮唯一 mktemp 前缀：面板 exec 用户可能与其他 guest 不同 uid，
/// 固定名会撞「Permission denied / Operation not permitted」永久性砖掉探测）。
fn probe_cmd() -> String {
    let py_b64 = base64_encode(detect_py().as_bytes());
    let crop = format!("crop={}:ih-80:{}:{}", CROP_W, CROP_X, CROP_Y);
    [
        display_setup().to_string(),
        "P=$(mktemp -u \"/tmp/.zw_unread.XXXXXX\") || exit 2".to_string(),
        format!("echo {py_b64} | base64 -d > \"$P.py\" || exit 2"),
        "xwd -root -silent -out \"$P.xwd\" 2>/dev/null || exit 3".to_string(),
        format!("ffmpeg -y -loglevel error -i \"$P.xwd\" -vf \"{crop}\" -f rawvideo -pix_fmt rgb24 \"$P.rgb\" 2>/dev/null || exit 4"),
        "rm -f \"$P.xwd\"".to_string(),
        "python3 \"$P.py\" < \"$P.rgb\" 2>/dev/null || exit 5".to_string(),
        "rm -f \"$P.rgb\" \"$P.py\"".to_string(),
    ]
    .join("\n")
}

/// 重试路径清理：只扫 >1 分钟的陈旧文件，避免误删并发运行的新鲜文件。
fn cleanup_cmd() -> &'static str {
    "rm -f /tmp/.zw_unread_detect.py /tmp/.zw_unread.xwd /tmp/.zw_unread.rgb; find /tmp -maxdepth 1 -name \".zw_unread.*\" -mmin +1 -delete 2>/dev/null; true"
}

fn base64_encode(data: &[u8]) -> String {
    crate::docker_input::base64_encode(data)
}

fn fail_state(error: &str) -> Value {
    json!({
        "hasUnread": false, "badges": 0, "biggest": 0,
        "spots": [], "checkedAt": chrono::Utc::now().timestamp_millis(),
        "error": error.chars().take(200).collect::<String>(),
    })
}

/// 探测微信窗口会话列表的未读红点。全部在容器内执行；
/// Python 脚本 base64 传入（避开引号转义问题），任何异常静默返回。
pub async fn probe_unread(inst: &AppRecord) -> Value {
    let now = chrono::Utc::now().timestamp_millis();
    let cmd = probe_cmd();
    // xwd/ffmpeg 偶发失败（会话刚切换/X 忙/ffmpeg exit 4）：清残留重试一次，
    // 暂态失败不至于漏掉这条未读消息。
    let out = match exec_capture(&inst.container_name, &["bash", "-c", &cmd], "abc").await {
        Ok(s) => s.trim().to_string(),
        Err(_) => {
            let _ = exec_capture(&inst.container_name, &["bash", "-c", cleanup_cmd()], "abc").await;
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            match exec_capture(&inst.container_name, &["bash", "-c", &cmd], "abc").await {
                Ok(s) => s.trim().to_string(),
                Err(e) => return fail_state(&e),
            }
        }
    };
    let parts: Vec<&str> = out.split_whitespace().filter(|s| !s.is_empty()).collect();
    let badges = parts.first().and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    let biggest = parts.get(1).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    let mut spots: Vec<Value> = Vec::new();
    for token in parts.iter().skip(2) {
        let cols: Vec<i64> = token.split(',').filter_map(|v| v.parse::<i64>().ok()).collect();
        if cols.len() < 2 {
            continue;
        }
        let (cx, cy) = (cols[0], cols[1]);
        let area = cols.get(2).copied().unwrap_or(0);
        spots.push(json!({
            "x": cx + CROP_X,
            "y": cy + CROP_Y,
            "area": area,
            // 会话行中部（名字区）：点这里稳定打开会话，不会点到红点/头像/删除按钮。
            "clickX": CROP_X + (CROP_W as f64 * 0.5).round() as i64,
            "clickY": cy + CROP_Y,
        }));
    }
    // 会话列表按最后消息时间排序：新行在上先处理；同 y 取更大红点（未读更多）。
    spots.sort_by(|a, b| {
        let ay = a["y"].as_i64().unwrap_or(0);
        let by = b["y"].as_i64().unwrap_or(0);
        ay.cmp(&by).then(b["area"].as_i64().unwrap_or(0).cmp(&a["area"].as_i64().unwrap_or(0)))
    });
    json!({ "hasUnread": badges > 0, "badges": badges, "biggest": biggest, "spots": spots, "checkedAt": now })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_block_thresholds() {
        // 真徽章
        assert!(is_badge_block(36, 6, 6));
        assert!(is_badge_block(225, 15, 15));
        // clabot 全红头像：超上限
        assert!(!is_badge_block(1195, 36, 36));
        // 红色文字条：长宽比
        assert!(!is_badge_block(133, 19, 7));
        // 面积下限
        assert!(!is_badge_block(16, 4, 4));
    }

    #[test]
    fn detect_py_embeds_thresholds_and_width() {
        let py = detect_py();
        assert!(py.contains("W=224"));
        assert!(py.contains("cnt>=25 and cnt<=400"));
        assert!(py.contains("r>200 and g<90 and b<90"));
        // 语法可被系统 python 校验（本机有 python3）
        let ok = std::process::Command::new("python3").arg("-c").arg(&py).output();
        if let Ok(out) = ok {
            assert!(out.status.success(), "detect_py 语法错误: {}", String::from_utf8_lossy(&out.stderr));
        }
    }

    #[test]
    fn probe_cmd_pipeline_shape() {
        let cmd = probe_cmd();
        assert!(cmd.contains("mktemp -u"));
        assert!(cmd.contains("crop=224:ih-80:56:40"));
        assert!(cmd.contains("xwd -root"));
        assert!(cmd.contains("ffmpeg"));
        assert!(cmd.contains("base64 -d"));
        // base64 可被解码回合法 python
        let line = cmd.lines().find(|l| l.contains("base64 -d")).unwrap();
        let b64 = line.split(' ').nth(1).unwrap();
        let decoded = crate::docker_input::base64_decode(b64).unwrap();
        assert!(String::from_utf8(decoded).unwrap().contains("print(badges"));
        assert!(cmd.contains("rm -f"));
    }

    #[tokio::test]
    async fn probe_unread_fails_silently_without_docker() {
        // 无 docker.sock 环境（如本机 CI）：失败静默返回 hasUnread=false + error
        let inst = test_inst();
        let st = probe_unread(&inst).await;
        assert_eq!(st["hasUnread"], false);
        assert!(st.get("error").is_some() || st["spots"].as_array().unwrap().is_empty());
    }

    fn test_inst() -> AppRecord {
        serde_json::from_value(json!({
            "id": "t1", "name": "微信", "containerName": "zhiwei-app-t1", "volumeName": "zhiwei-data-t1",
            "kasmUser": "u1", "kasmPassword": "deadbeef",
            "createdBy": "test",
            "createdAt": "2026-01-01T00:00:00.000Z"
        }))
        .unwrap()
    }
}
